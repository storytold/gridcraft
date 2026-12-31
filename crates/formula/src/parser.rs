//! Pratt parser: tokens → [`Expr`].

use std::sync::Arc;

use gridcraft_core::addr::{letters_to_col, parse_a1_prefix};
use gridcraft_core::{CellError, MAX_COLS, MAX_ROWS};

use crate::ast::{Anchor, BinOp, Expr, RefKind, Reference, SheetSel, StructItem, StructRef, TrimMode, UnOp};
use crate::lexer::{Tok, Token, tokenize_locale};

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{msg}")]
pub struct ParseError {
    pub msg: String,
    pub pos: usize,
}

pub(crate) const MAX_DEPTH: usize = 256;

/// Longest formula accepted, in characters: Excel's limit for formula contents. It also bounds
/// the depth of the trees long operator chains build (`1+1+…`), which dropping and evaluating
/// walk recursively; without it a formula of a few hundred kilobytes in a file overflows the stack.
pub const MAX_FORMULA_LEN: usize = 8_192;

/// Parses formula text. A leading `=` (or `+`/`-` as Lotus users type) is accepted and skipped
/// for `=`.
pub fn parse(src: &str) -> Result<Expr, ParseError> {
    parse_syntax(src, crate::FormulaLocale::En)
}

/// Parses a defined name's formula. Unlike a cell formula, a comma at the top level is the
/// union operator: Excel stores and shows a name over several ranges as `Sheet1!$A$1,Sheet1!$C$1`.
pub fn parse_name(src: &str) -> Result<Expr, ParseError> {
    parse_top(src, crate::FormulaLocale::En, true)
}

/// Most closing parentheses [`parse_closing_parens`] adds.
const MAX_CLOSED_PARENS: usize = 8;

/// Parses formula text as typed into a cell with `parse`, closing up to eight missing `)` at the
/// end as Excel does (`SUM(1,2` enters `SUM(1,2)`). When no number of `)` makes it parse, the
/// error describes the text as typed: `1+` is "unexpected end of formula", not "unexpected `)`".
pub fn parse_closing_parens<T>(src: &str, parse: impl Fn(&str) -> Result<T, ParseError>) -> Result<T, ParseError> {
    let typed = match parse(src) {
        Ok(parsed) => return Ok(parsed),
        Err(e) => e,
    };
    let mut text = src.to_string();
    for _ in 0..MAX_CLOSED_PARENS {
        text.push(')');
        if let Ok(parsed) = parse(&text) {
            return Ok(parsed);
        }
    }
    Err(typed)
}

/// Parses tokens another syntax's tokenizer produced (OpenFormula, say) with this grammar, so a
/// caller with its own lexer builds the same [`Expr`]. A [`Tok::Space`] is the intersection
/// operator where it stands between the end of one operand and the start of another; anywhere
/// else it is dropped, as the text parser drops it. A [`Tok::Ref`] is a reference the tokenizer
/// has already read; it must lie on the grid (rows and columns within Excel's limits) or the
/// tokens are refused. Its ends are kept in the order given, as the text parser keeps `B2:A1`.
/// The token list need not end with [`Tok::Eof`]; one anywhere else is an error.
///
/// The tokens are bounded as text is: at most [`MAX_FORMULA_LEN`] tokens, at most
/// [`MAX_FORMULA_LEN`] characters of text, names, sheet names and structured-reference bodies
/// in all, and the same nesting limits. Every token must print as text that parses back to the
/// same tree, so these are refused: a number that is negative (a minus is [`Tok::Op`]) or not
/// finite; a sheet name that is empty or holds `:`; a [`Tok::Word`] or [`Tok::Func`] the A1
/// tokenizer would not read from its text (an empty one, `A!1`, or a row number such as the `1`
/// of `1:3`: pass rows as a [`Tok::Ref`]); a word directly before `(`; [`Tok::Trim`], which
/// only Excel's syntax has; and any other tree whose printed text reads back differently (an
/// operand next to `:` that would regroup or read as rows: put it in parentheses). A number
/// longer than the 15 significant digits text keeps is accepted as it is. The printed text is
/// bounded as typed text is, so a string that only fits without its quotes is refused.
///
/// Only this grammar's operators are read: OpenFormula's `~` union is not handled here, so a
/// tokenizer for that syntax translates it itself.
pub fn parse_tokens(toks: Vec<Token>) -> Result<Expr, ParseError> {
    if toks.len() > MAX_FORMULA_LEN {
        return Err(ParseError { msg: format!("formula has more than {MAX_FORMULA_LEN} tokens"), pos: 0 });
    }
    let mut chars = 0usize;
    for t in &toks {
        chars = chars.saturating_add(token_chars(&t.tok));
        if chars > MAX_FORMULA_LEN {
            return Err(ParseError { msg: format!("formula is longer than {MAX_FORMULA_LEN} characters"), pos: t.start });
        }
        let bad = match &t.tok {
            Tok::Ref(r) if !reference_on_grid(r) => Some("reference is outside the sheet"),
            Tok::Ref(Reference { sheet: SheetSel::Named(a), .. }) if !sheet_name_ok(a) => Some(BAD_SHEET),
            Tok::Ref(Reference { sheet: SheetSel::Span(a, b), .. }) if !sheet_name_ok(a) || !sheet_name_ok(b) => Some(BAD_SHEET),
            Tok::Sheet(a, b) if !sheet_name_ok(a) || b.as_deref().is_some_and(|b| !sheet_name_ok(b)) => Some(BAD_SHEET),
            Tok::Number(n) if !n.is_finite() => Some("number too large"),
            // `-1` prints as text that reads back as negation of 1, a different tree.
            Tok::Number(n) if n.is_sign_negative() => Some("negative number (a minus is an operator)"),
            Tok::Trim(_) => Some("trim range operator"),
            Tok::Word(w) if !lexes_as(w, &t.tok) => Some("not a name or reference"),
            Tok::Func(f) if !lexes_as(&format!("{f}("), &t.tok) => Some("not a function name"),
            _ => None,
        };
        if let Some(msg) = bad {
            return Err(ParseError { msg: msg.into(), pos: t.start });
        }
    }
    // The end token may only close the list: anything after it would be dropped unread.
    if let Some(i) = toks.iter().position(|t| t.tok == Tok::Eof)
        && i + 1 < toks.len()
    {
        return Err(ParseError { msg: "tokens after the end of the formula".into(), pos: toks.get(i + 1).map_or(0, |t| t.start) });
    }
    // A name before `(` is a function name to the A1 tokenizer, so `Word` + `(` has no text form.
    if let Some(w) = toks.windows(2).find(|w| matches!(w, [a, b] if matches!(a.tok, Tok::Word(_)) && b.tok == Tok::LParen)) {
        return Err(ParseError { msg: "name directly before `(`".into(), pos: w.first().map_or(0, |t| t.start) });
    }
    let toks = significant_spaces(toks);
    // No source text: error messages describe the tokens.
    let mut p = Parser { src: "", toks, i: 0, depth: 0, locale: crate::FormulaLocale::En };
    let e = p.expr(0, false)?;
    let e = finish(&mut p, e)?;
    prints_back(e)
}

/// Refuses a tree whose printed text reads back as a different tree. The checks above refuse
/// the token shapes known to have no text form with a precise message; this catches the rest
/// (an operand next to `:` that regroups, such as `A1` `:` `B2:C3` printed as `A1:B2:C3`, or
/// numbers either side of `:` read back as rows). A number is compared as it prints: text keeps
/// 15 significant digits, so a longer literal still reads back as the same formula.
fn prints_back(e: Expr) -> Result<Expr, ParseError> {
    let as_printed = e.clone().map(&mut |n| match n {
        Expr::Number(v) => Expr::Number(crate::printer::number(v).parse().unwrap_or(v)),
        other => other,
    });
    match parse_syntax(&crate::printer::print(&e), crate::FormulaLocale::En) {
        Ok(back) if back == as_printed => Ok(e),
        _ => Err(ParseError { msg: "tokens with no formula text that reads back the same".into(), pos: 0 }),
    }
}

const BAD_SHEET: &str = "sheet name empty or holding `:`";

/// A sheet name prints as text that reads back as the same name: not empty, and no `:`, which
/// would read back as a span of sheets.
fn sheet_name_ok(name: &str) -> bool {
    !name.is_empty() && !name.contains(':')
}

/// The characters of text a token carries (its strings and sheet names).
fn token_chars(t: &Tok) -> usize {
    let sheet = |s: &SheetSel| match s {
        SheetSel::Current => 0,
        SheetSel::Named(n) => n.chars().count(),
        SheetSel::Span(a, b) => a.chars().count().saturating_add(b.chars().count()),
    };
    match t {
        Tok::Text(s) | Tok::Word(s) | Tok::Func(s) | Tok::Struct(s) => s.chars().count(),
        Tok::Sheet(a, b) => a.chars().count().saturating_add(b.as_deref().map_or(0, |b| b.chars().count())),
        Tok::Ref(r) => sheet(&r.sheet),
        _ => 0,
    }
}

/// Whether the A1 tokenizer reads `src` as exactly the one token `tok`: a word or function name
/// from another tokenizer must print as text that parses back to it.
fn lexes_as(src: &str, tok: &Tok) -> bool {
    match tokenize_locale(src, crate::FormulaLocale::En) {
        Ok(toks) => matches!(toks.as_slice(), [only] | [only, Token { tok: Tok::Eof, .. }] if only.tok == *tok),
        Err(_) => false,
    }
}

/// Whether every row and column a reference names is on the grid.
fn reference_on_grid(r: &Reference) -> bool {
    let anchor = |a: &Anchor| a.row < MAX_ROWS && a.col < MAX_COLS;
    match &r.kind {
        RefKind::Cell(a) => anchor(a),
        RefKind::Range(a, b) => anchor(a) && anchor(b),
        RefKind::Rows(r0, _, r1, _) => *r0 < MAX_ROWS && *r1 < MAX_ROWS,
        RefKind::Cols(c0, _, c1, _) => *c0 < MAX_COLS && *c1 < MAX_COLS,
    }
}

pub(crate) fn parse_syntax(src: &str, locale: crate::FormulaLocale) -> Result<Expr, ParseError> {
    parse_top(src, locale, false)
}

fn parse_top(src: &str, locale: crate::FormulaLocale, allow_union: bool) -> Result<Expr, ParseError> {
    let body = src.strip_prefix('=').unwrap_or(src);
    if body.len() > MAX_FORMULA_LEN && body.chars().count() > MAX_FORMULA_LEN {
        return Err(ParseError { msg: format!("formula is longer than {MAX_FORMULA_LEN} characters"), pos: 0 });
    }
    let toks = tokenize_locale(body, locale).map_err(|e| ParseError { msg: e.msg, pos: e.pos })?;
    let toks = significant_spaces(toks);
    let mut p = Parser { src: body, toks, i: 0, depth: 0, locale };
    let e = p.expr(0, allow_union)?;
    finish(&mut p, e)
}

/// Checks that the parser stopped at the end and that `e` is not nested too deeply as a whole.
fn finish(p: &mut Parser, e: Expr) -> Result<Expr, ParseError> {
    match p.peek() {
        Tok::Eof if wrapper_height(&e) > MAX_DEPTH => Err(ParseError { msg: "formula is nested too deeply".into(), pos: 0 }),
        Tok::Eof => Ok(e),
        Tok::Number(_) | Tok::Text(_) | Tok::Sheet(..) => Err(p.err(format!("unexpected {}", p.typed(p.i)))),
        t => Err(p.err(format!("unexpected {}", describe(t)))),
    }
}

/// The most unary operators, parentheses and invocations on one path of `e`. The parser bounds
/// each level's postfix wrappers by its own depth, so levels inside levels can still stack them
/// far past [`MAX_DEPTH`]; code that maps over the tree recurses once per wrapper.
fn wrapper_height(e: &Expr) -> usize {
    let mut most = 0;
    let mut pending = vec![(e, 0usize)];
    while let Some((e, h)) = pending.pop() {
        most = most.max(h);
        match e {
            Expr::Unary(_, a) | Expr::Paren(a) => pending.push((a, h + 1)),
            Expr::Invoke(callee, args) => {
                pending.push((callee, h + 1));
                pending.extend(args.iter().map(|a| (a, h + 1)));
            }
            Expr::Binary(_, a, b) => pending.extend([(&**a, h), (&**b, h)]),
            Expr::Call(_, args) => pending.extend(args.iter().map(|a| (a, h))),
            Expr::Array(rows) => pending.extend(rows.iter().flatten().map(|a| (a, h))),
            _ => {}
        }
    }
    most
}

/// A token as the person typed it, for error messages.
fn describe(t: &Tok) -> String {
    match t {
        Tok::Number(n) => format!("`{n}`"),
        Tok::Text(text) => format!("`\"{text}\"`"),
        Tok::Bool(b) => (if *b { "`TRUE`" } else { "`FALSE`" }).into(),
        Tok::Error(e) => format!("`{e}`"),
        Tok::Word(w) => format!("`{w}`"),
        Tok::Sheet(first, Some(last)) => format!("`{first}:{last}!`"),
        Tok::Sheet(first, None) => format!("`{first}!`"),
        Tok::Func(name) => format!("`{name}(`"),
        Tok::Struct(body) => format!("`[{body}]`"),
        // Only a token list carries one, and it has no text as typed.
        Tok::Ref(_) => "a reference".into(),
        Tok::Op(op) => format!("`{op}`"),
        Tok::LParen => "`(`".into(),
        Tok::RParen => "`)`".into(),
        Tok::LBrace => "`{`".into(),
        Tok::RBrace => "`}`".into(),
        Tok::Comma => "`,`".into(),
        Tok::Semicolon => "`;`".into(),
        Tok::Colon => "`:`".into(),
        Tok::Trim(TrimMode::Leading) => "`.:`".into(),
        Tok::Trim(TrimMode::Trailing) => "`:.`".into(),
        Tok::Trim(TrimMode::All) => "`.:.`".into(),
        Tok::Space => "a space".into(),
        Tok::Eof => "end of formula".into(),
    }
}

/// Keeps a space token only where it is the intersection operator: between the end of an
/// operand and the start of another.
fn significant_spaces(toks: Vec<Token>) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::with_capacity(toks.len());
    for (i, t) in toks.iter().enumerate() {
        if t.tok == Tok::Space {
            // `Tok::Ref` only comes from another syntax's tokenizer (see `parse_tokens`).
            let prev_end = out.last().is_some_and(|p| matches!(p.tok, Tok::Word(_) | Tok::RParen | Tok::Struct(_) | Tok::Error(_) | Tok::Ref(_)));
            let next_start = toks
                .get(i + 1)
                .is_some_and(|n| matches!(n.tok, Tok::Word(_) | Tok::Sheet(..) | Tok::LParen | Tok::Func(_) | Tok::Error(_) | Tok::Ref(_)));
            if prev_end && next_start {
                out.push(t.clone());
            }
            continue;
        }
        out.push(t.clone());
    }
    out
}

struct Parser<'a> {
    /// The text the tokens' spans point into.
    src: &'a str,
    toks: Vec<Token>,
    i: usize,
    depth: usize,
    locale: crate::FormulaLocale,
}

fn word_is_cols(w: &str) -> Option<(u32, bool)> {
    let abs = w.starts_with('$');
    letters_to_col(w.trim_start_matches('$')).map(|c| (c, abs))
}

fn word_is_row(w: &str) -> Option<(u32, bool)> {
    let abs = w.starts_with('$');
    let n: u32 = w.trim_start_matches('$').parse().ok()?;
    if n == 0 || n > MAX_ROWS { None } else { Some((n - 1, abs)) }
}

fn word_is_cell(w: &str) -> Option<Anchor> {
    let (col, row, col_abs, row_abs, rest) = parse_a1_prefix(w)?;
    if !rest.is_empty() {
        return None;
    }
    Some(Anchor { row, col, row_abs, col_abs })
}

/// `_xlfn.XLOOKUP` → `XLOOKUP`. `_xludf.` is kept (`_xludf.SUM`): it marks a user-defined
/// function, never the built-in of the same name, and files need it back.
pub fn normalize_function_name(name: &str) -> String {
    let u = name.to_ascii_uppercase();
    for p in ["_XLFN._XLWS.", "_XLFN.", "_XLWS."] {
        if let Some(r) = u.strip_prefix(p) {
            return r.to_string();
        }
    }
    match u.strip_prefix("_XLUDF.") {
        Some(r) => format!("_xludf.{r}"),
        None => u,
    }
}

impl Parser<'_> {
    /// The token at `index` for an error message. Its text as typed: a number's or a string's value
    /// would lose `2.00`'s zeros or `"a""b"`'s doubled quotes, and a sheet's its quotes. A token list
    /// has no text, so its empty spans fall back to the token itself.
    fn typed(&self, index: usize) -> String {
        let Some(token) = self.toks.get(index) else { return describe(&Tok::Eof) };
        match (&token.tok, self.src.get(token.start..token.end)) {
            (Tok::Number(_) | Tok::Text(_) | Tok::Sheet(..), Some(text)) if !text.is_empty() => format!("`{text}`"),
            (tok, _) => describe(tok),
        }
    }
    /// The token [`Parser::next`] just returned, for an error message.
    fn typed_last(&self, t: &Tok) -> String {
        if matches!(t, Tok::Number(_) | Tok::Text(_) | Tok::Sheet(..)) { self.typed(self.i.saturating_sub(1)) } else { describe(t) }
    }
    fn peek(&self) -> &Tok {
        self.toks.get(self.i).map(|t| &t.tok).unwrap_or(&Tok::Eof)
    }
    fn peek_at(&self, k: usize) -> &Tok {
        self.toks.get(self.i + k).map(|t| &t.tok).unwrap_or(&Tok::Eof)
    }
    fn pos(&self) -> usize {
        self.toks.get(self.i).map(|t| t.start).unwrap_or(0)
    }
    fn next(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.i < self.toks.len() {
            self.i += 1;
        }
        t
    }
    fn err(&self, msg: impl Into<String>) -> ParseError {
        ParseError { msg: msg.into(), pos: self.pos() }
    }
    fn expect(&mut self, t: Tok) -> Result<(), ParseError> {
        if *self.peek() == t {
            self.next();
            Ok(())
        } else {
            Err(self.err(format!("expected {}, found {}", describe(&t), self.typed(self.i))))
        }
    }

    fn binop(&self, allow_union: bool) -> Option<BinOp> {
        Some(match self.peek() {
            Tok::Op("+") => BinOp::Add,
            Tok::Op("-") => BinOp::Sub,
            Tok::Op("*") => BinOp::Mul,
            Tok::Op("/") => BinOp::Div,
            Tok::Op("^") => BinOp::Pow,
            Tok::Op("&") => BinOp::Concat,
            Tok::Op("=") => BinOp::Eq,
            Tok::Op("<>") => BinOp::Ne,
            Tok::Op("<") => BinOp::Lt,
            Tok::Op(">") => BinOp::Gt,
            Tok::Op("<=") => BinOp::Le,
            Tok::Op(">=") => BinOp::Ge,
            Tok::Colon => BinOp::Range,
            Tok::Space => BinOp::Intersect,
            Tok::Comma if allow_union => BinOp::Union,
            _ => return None,
        })
    }

    fn expr(&mut self, min_bp: u8, allow_union: bool) -> Result<Expr, ParseError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err("formula is nested too deeply"));
        }
        let mut lhs = self.prefix(allow_union)?;
        // Postfix operators (`%`, invoking a result) wrap `lhs` without recursing: they count
        // towards the nesting limit, so `1%%%…` can't build a tree deeper than it.
        let mut postfix = 0;
        loop {
            if *self.peek() == Tok::Op("%") {
                if 70 < min_bp {
                    break;
                }
                postfix += 1;
                if self.depth + postfix > MAX_DEPTH {
                    return Err(self.err("formula is nested too deeply"));
                }
                self.next();
                lhs = Expr::Unary(UnOp::Percent, Box::new(lhs));
                continue;
            }
            if *self.peek() == Tok::LParen && matches!(lhs, Expr::Call(..) | Expr::Invoke(..) | Expr::Paren(_) | Expr::Name(_)) {
                // Invoking a LAMBDA result.
                if let Expr::Name(_) = lhs {
                    // A name followed by '(' was lexed as Func; this is `(name)(…)` only.
                }
                postfix += 1;
                if self.depth + postfix > MAX_DEPTH {
                    return Err(self.err("formula is nested too deeply"));
                }
                self.next();
                let args = self.args()?;
                lhs = Expr::Invoke(Box::new(lhs), args);
                continue;
            }
            if let Tok::Trim(mode) = *self.peek() {
                // A trim reference is the range operator with a modifier: same binding power.
                let bp = BinOp::Range.precedence();
                if bp < min_bp {
                    break;
                }
                self.next();
                let rhs = self.expr(bp + 1, allow_union)?;
                lhs = Expr::Unary(UnOp::Trim(mode), Box::new(combine(BinOp::Range, lhs, rhs)));
                continue;
            }
            let Some(op) = self.binop(allow_union) else { break };
            let bp = op.precedence();
            if bp < min_bp {
                break;
            }
            self.next();
            let rhs = self.expr(bp + 1, allow_union)?;
            lhs = combine(op, lhs, rhs);
        }
        self.depth -= 1;
        Ok(lhs)
    }

    fn args(&mut self) -> Result<Vec<Expr>, ParseError> {
        let mut args = Vec::new();
        if *self.peek() == Tok::RParen {
            self.next();
            return Ok(args);
        }
        loop {
            let a = match self.peek() {
                Tok::Comma | Tok::RParen => Expr::Missing,
                _ => self.expr(0, false)?,
            };
            args.push(a);
            match self.next() {
                Tok::Comma => continue,
                Tok::RParen => break,
                t => return Err(self.err(format!("expected `,` or `)`, found {}", self.typed_last(&t)))),
            }
        }
        if args.len() > 255 {
            return Err(self.err("too many arguments"));
        }
        Ok(args)
    }

    fn prefix(&mut self, allow_union: bool) -> Result<Expr, ParseError> {
        match self.next() {
            Tok::Number(n) => Ok(Expr::Number(n)),
            Tok::Text(s) => Ok(Expr::Text(Arc::from(s))),
            Tok::Bool(b) => Ok(Expr::Bool(b)),
            Tok::Error(e) => Ok(Expr::Error(e)),
            Tok::Ref(r) => Ok(Expr::Ref(r)),
            Tok::Op("-") => Ok(Expr::Unary(UnOp::Neg, Box::new(self.expr(60, allow_union)?))),
            Tok::Op("+") => Ok(Expr::Unary(UnOp::Plus, Box::new(self.expr(60, allow_union)?))),
            Tok::Op("@") => Ok(Expr::Unary(UnOp::At, Box::new(self.expr(95, allow_union)?))),
            Tok::LParen => {
                let e = self.expr(0, true)?;
                self.expect(Tok::RParen)?;
                Ok(Expr::Paren(Box::new(e)))
            }
            Tok::LBrace => self.array(),
            Tok::Func(name) => {
                let name = normalize_function_name(&name);
                let mut args = self.args()?;
                // Files write `A1#` as `_xlfn.ANCHORARRAY(A1)`.
                if name == "ANCHORARRAY"
                    && let [Expr::Ref(Reference { kind: RefKind::Cell(_), .. })] = args.as_slice()
                    && let Some(r) = args.pop()
                {
                    return Ok(Expr::Unary(UnOp::Spill, Box::new(r)));
                }
                // Files write `@x` as `_xlfn.SINGLE(x)`; `SINGLE(A1:A3*2)` is `@(A1:A3*2)`.
                if name == "SINGLE"
                    && args.len() == 1
                    && let Some(x) = args.pop()
                {
                    let x = match x {
                        Expr::Binary(..) | Expr::Unary(UnOp::Neg | UnOp::Plus | UnOp::Percent, _) => Expr::Paren(Box::new(x)),
                        x => x,
                    };
                    return Ok(Expr::Unary(UnOp::At, Box::new(x)));
                }
                // Files may spell a trim reference as a function call (`_xlfn._TRO_ALL(A1:E10)`).
                let trim = match name.as_str() {
                    "_TRO_LEADING" => Some(TrimMode::Leading),
                    "_TRO_TRAILING" => Some(TrimMode::Trailing),
                    "_TRO_ALL" => Some(TrimMode::All),
                    _ => None,
                };
                if let Some(mode) = trim
                    && args.len() == 1
                    && let Some(x) = args.pop()
                {
                    return Ok(Expr::Unary(UnOp::Trim(mode), Box::new(x)));
                }
                Ok(Expr::Call(name, args))
            }
            Tok::Sheet(a, b) => {
                let sheet = match b {
                    Some(b) => SheetSel::Span(a, b),
                    None => SheetSel::Named(a),
                };
                match self.next() {
                    Tok::Word(w) => self.reference_from_word(sheet, &w),
                    Tok::Error(CellError::Ref) => Ok(Expr::Error(CellError::Ref)),
                    t => Err(self.err(format!("expected a reference after the sheet name, found {}", self.typed_last(&t)))),
                }
            }
            Tok::Word(w) => {
                if let Tok::Struct(_) = self.peek()
                    && word_is_cell(&w).is_none()
                {
                    let pos = self.pos();
                    let Tok::Struct(body) = self.next() else { return Err(self.err("internal")) };
                    return parse_struct(&w, &body).map(Expr::Struct).map_err(|msg| ParseError { msg, pos });
                }
                self.reference_from_word(SheetSel::Current, &w)
            }
            Tok::Struct(body) => parse_struct("", &body).map(Expr::Struct).map_err(|msg| self.err(msg)),
            t => Err(self.err(format!("unexpected {}", self.typed_last(&t)))),
        }
    }

    /// A word after an optional sheet: a cell, a column/row range (`A:C`, `3:5`) or a name. A
    /// trim operator (`A1:.E10`, `A:.A`) in place of the colon wraps the range in
    /// [`UnOp::Trim`].
    fn reference_from_word(&mut self, sheet: SheetSel, w: &str) -> Result<Expr, ParseError> {
        let trim = match self.peek() {
            Tok::Colon => Some(None),
            Tok::Trim(mode) => Some(Some(*mode)),
            _ => None,
        };
        let wrap = |kind: RefKind, sheet: SheetSel| {
            let r = Expr::Ref(Reference { sheet, kind });
            match trim {
                Some(Some(mode)) => Expr::Unary(UnOp::Trim(mode), Box::new(r)),
                _ => r,
            }
        };
        if let Some(a) = word_is_cell(w) {
            // Cell, possibly `A1:B2` (merged here so the sheet applies to both ends).
            if trim.is_some()
                && let Tok::Word(w2) = self.peek_at(1)
                && let Some(b) = word_is_cell(w2)
            {
                self.next();
                self.next();
                return Ok(wrap(RefKind::Range(a, b), sheet));
            }
            let cell = Expr::Ref(Reference { sheet, kind: RefKind::Cell(a) });
            if *self.peek() == Tok::Op("#") {
                self.next();
                return Ok(Expr::Unary(UnOp::Spill, Box::new(cell)));
            }
            return Ok(cell);
        }
        let second = match self.peek_at(1) {
            Tok::Word(w2) => Some(w2.clone()),
            Tok::Number(n) if n.fract() == 0.0 && *n >= 1.0 => Some(format!("{n}")),
            _ => None,
        };
        if trim.is_some()
            && let Some(w2) = second
        {
            if let (Some((c0, a0)), Some((c1, a1))) = (word_is_cols(w), word_is_cols(&w2)) {
                self.next();
                self.next();
                return Ok(wrap(RefKind::Cols(c0, a0, c1, a1), sheet));
            }
            if let (Some((r0, a0)), Some((r1, a1))) = (word_is_row(w), word_is_row(&w2)) {
                self.next();
                self.next();
                return Ok(wrap(RefKind::Rows(r0, a0, r1, a1), sheet));
            }
        }
        if sheet != SheetSel::Current {
            // Sheet-scoped name `Sheet1!MyName`.
            if let SheetSel::Named(s) = sheet {
                return Ok(Expr::Name(format!("{s}!{w}")));
            }
            return Err(self.err("invalid 3-D reference"));
        }
        if w.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Err(self.err(format!("unexpected `{w}`")));
        }
        // A function passed by name is saved as `_xleta.SUM`.
        if let Some(f) = w.get(..7).filter(|p| p.eq_ignore_ascii_case("_xleta.")).and_then(|_| w.get(7..)) {
            return Ok(Expr::Name(f.to_ascii_uppercase()));
        }
        Ok(Expr::Name(w.to_string()))
    }

    fn array(&mut self) -> Result<Expr, ParseError> {
        let mut rows = vec![Vec::new()];
        loop {
            let el = match self.next() {
                Tok::Number(n) => Expr::Number(n),
                Tok::Op("-") => match self.next() {
                    Tok::Number(n) => Expr::Number(-n),
                    t => return Err(self.err(format!("expected a number in array, found {}", self.typed_last(&t)))),
                },
                Tok::Op("+") => match self.next() {
                    Tok::Number(n) => Expr::Number(n),
                    t => return Err(self.err(format!("expected a number in array, found {}", self.typed_last(&t)))),
                },
                Tok::Text(s) => Expr::Text(Arc::from(s)),
                Tok::Bool(b) => Expr::Bool(b),
                Tok::Word(w) if self.locale != crate::FormulaLocale::En => crate::input::boolean_alias(&w, self.locale)
                    .map(Expr::Bool)
                    .ok_or_else(|| self.err(format!("array constants may only contain constants, found {}", describe(&Tok::Word(w)))))?,
                Tok::Error(e) => Expr::Error(e),
                t => return Err(self.err(format!("array constants may only contain constants, found {}", self.typed_last(&t)))),
            };
            if let Some(r) = rows.last_mut() {
                r.push(el);
            }
            match self.next() {
                Tok::Comma => {}
                Tok::Semicolon => rows.push(Vec::new()),
                Tok::RBrace => break,
                t => return Err(self.err(format!("expected `,`, `;` or `}}`, found {}", self.typed_last(&t)))),
            }
        }
        let w = rows.first().map_or(0, Vec::len);
        if rows.iter().any(|r| r.len() != w) {
            return Err(self.err("array rows must have the same length"));
        }
        Ok(Expr::Array(rows))
    }
}

/// Folds `A1:B2`-like range operations of two plain refs into a single reference.
fn combine(op: BinOp, lhs: Expr, rhs: Expr) -> Expr {
    if op == BinOp::Range
        && let (Expr::Ref(a), Expr::Ref(b)) = (&lhs, &rhs)
        && b.sheet == SheetSel::Current
        && let (RefKind::Cell(x), RefKind::Cell(y)) = (&a.kind, &b.kind)
    {
        return Expr::Ref(Reference { sheet: a.sheet.clone(), kind: RefKind::Range(*x, *y) });
    }
    Expr::Binary(op, Box::new(lhs), Box::new(rhs))
}

/// Parses the inside of `Table[...]`. Text between the bracketed items may only be the `,` and
/// `:` separators, except one unbracketed column after `[#This Row],` (`[[#This Row],Units]`,
/// how some writers spell `[@Units]`); anything else is an error rather than dropped.
pub fn parse_struct(table: &str, body: &str) -> Result<StructRef, String> {
    let mut specifiers = Vec::new();
    let mut cols: Vec<String> = Vec::new();
    // Spaces at the edges of a column name are part of it (`Table1[Qty ]` names `Qty `), so the
    // untrimmed body is what a lone column is read from.
    let raw = body;
    let body = body.trim();
    let unescape = |s: &str| {
        let mut out = String::new();
        let mut it = s.chars();
        while let Some(c) = it.next() {
            if c == '\'' {
                if let Some(n) = it.next() {
                    out.push(n);
                }
            } else {
                out.push(c);
            }
        }
        out
    };
    let item = |s: &str| -> Option<StructItem> {
        match s.trim().to_ascii_lowercase().as_str() {
            "#all" => Some(StructItem::All),
            "#data" => Some(StructItem::Data),
            "#headers" => Some(StructItem::Headers),
            "#totals" => Some(StructItem::Totals),
            "#this row" => Some(StructItem::ThisRow),
            _ => None,
        }
    };
    let unexpected = |gap: &str| format!("unexpected `{gap}` in structured reference");
    // A column name may hold `[` and `]` only when escaped with `'`.
    let column = |s: &str| -> Result<String, String> {
        let mut esc = false;
        for c in s.chars() {
            match c {
                _ if esc => esc = false,
                '\'' => esc = true,
                '[' | ']' => return Err(unexpected(s)),
                _ => {}
            }
        }
        Ok(unescape(s))
    };
    if !body.starts_with('[') {
        // Simple: [Col], [@Col], [#Headers], [@]
        if let Some(rest) = body.strip_prefix('@') {
            specifiers.push(StructItem::ThisRow);
            let rest = rest.trim();
            let rest = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')).unwrap_or(rest);
            if !rest.is_empty() {
                cols.push(column(rest)?);
            }
        } else if let Some(i) = item(body) {
            specifiers.push(i);
        } else if !body.is_empty() {
            cols.push(column(raw)?);
        }
    } else {
        // [[#Headers],[Col1]:[Col3]], [[#This Row],[Col 1]] or [[#This Row],Col1]
        let mut parts = Vec::new();
        let mut depth = 0;
        let mut cur = String::new();
        // Text between bracketed items.
        let mut gap = String::new();
        let mut esc = false;
        for c in body.chars() {
            if esc {
                cur.push(c);
                esc = false;
                continue;
            }
            match c {
                '\'' if depth > 0 => {
                    cur.push(c);
                    esc = true;
                }
                '[' => {
                    if depth == 0 {
                        if !matches!(gap.trim(), "" | "," | ":") {
                            return Err(unexpected(gap.trim()));
                        }
                        gap.clear();
                    }
                    depth += 1;
                    if depth > 1 {
                        cur.push(c);
                    }
                }
                ']' => {
                    if depth == 0 {
                        return Err(unexpected("]"));
                    }
                    depth -= 1;
                    if depth > 0 {
                        cur.push(c);
                    } else {
                        parts.push(std::mem::take(&mut cur));
                    }
                }
                _ if depth > 0 => cur.push(c),
                _ => gap.push(c),
            }
        }
        if depth > 0 {
            return Err("unclosed `[` in structured reference".to_string());
        }
        for p in parts {
            if let Some(i) = item(&p) {
                specifiers.push(i);
            } else {
                cols.push(column(&p)?);
            }
        }
        let tail = gap.trim();
        if !tail.is_empty() {
            let bare = tail.strip_prefix(',').map(str::trim).unwrap_or("");
            let simple = !bare.is_empty() && !bare.chars().any(|c| matches!(c, '[' | ']' | '#' | '\'' | ',' | ':'));
            if !(simple && specifiers == [StructItem::ThisRow] && cols.is_empty()) {
                return Err(unexpected(tail));
            }
            cols.push(bare.to_string());
        }
    }
    if cols.len() > 2 {
        return Err("a structured reference names at most two columns".to_string());
    }
    let mut it = cols.into_iter();
    let col_start = it.next();
    let col_end = it.next();
    Ok(StructRef { table: table.to_string(), specifiers, col_start, col_end })
}

#[cfg(test)]
mod expect_tests {
    use super::*;

    /// `expect` names the token it expected, which was not read, not the token read before it.
    #[test]
    fn expect_names_the_expected_token() {
        let body = "1+2";
        let toks = significant_spaces(tokenize_locale(body, crate::FormulaLocale::En).unwrap());
        let mut p = Parser { src: body, toks, i: 0, depth: 0, locale: crate::FormulaLocale::En };
        p.next();
        let e = p.expect(Tok::Number(3.0)).unwrap_err();
        assert!(e.msg.starts_with(&format!("expected {}, ", describe(&Tok::Number(3.0)))), "{}", e.msg);
    }

    /// A sheet is named as typed, with its quotes.
    #[test]
    fn an_unexpected_sheet_keeps_its_quotes() {
        let e = parse("=1 'My Sheet'!A1").unwrap_err();
        assert!(e.msg.contains("`'My Sheet'!`"), "{}", e.msg);
    }

    /// A token list has no text, so a token with an empty span is named by its value.
    #[test]
    fn a_token_list_names_the_token_not_its_empty_text() {
        let toks = [Tok::LParen, Tok::Number(1.0), Tok::Number(2.0)].map(|tok| Token { tok, start: 0, end: 0 }).to_vec();
        let mut p = Parser { src: "", toks, i: 0, depth: 0, locale: crate::FormulaLocale::En };
        p.next();
        p.next();
        let e = p.expect(Tok::RParen).unwrap_err();
        assert_eq!(e.msg, "expected `)`, found `2`");
    }
}
