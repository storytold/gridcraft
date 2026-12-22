//! A syntax sanity check: strings, comments and brackets are balanced, and the source is not
//! empty. It does not parse TypeScript and never runs anything: the runtime reports real
//! grammar errors with their line. This catches the damage that makes a script fail before its
//! first statement, and it costs no dependency.

use std::fmt;

/// What is wrong with a script and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    pub message: String,
    /// 1-based line of the problem.
    pub line: u32,
    /// 1-based column of the problem, in characters.
    pub column: u32,
}

impl SyntaxError {
    pub(crate) fn new(message: impl Into<String>, line: u32, column: u32) -> Self {
        SyntaxError { message: message.into(), line, column }
    }
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (line {}, column {})", self.message, self.line, self.column)
    }
}

impl std::error::Error for SyntaxError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Normal,
    Single,
    Double,
    Template,
    LineComment,
    BlockComment,
    Regex,
}

#[derive(Clone, Copy, Debug)]
struct Open {
    ch: char,
    line: u32,
    column: u32,
    /// `{` that opened a `${…}` inside a template literal.
    template: bool,
    /// The string mode the `${…}` expression returns to.
    return_mode: Mode,
    /// A `(` that follows `if`/`while`/`for`/`with`: its `)` can be followed by a statement,
    /// so a `/` there starts a regular expression.
    control: bool,
    /// The `(` that follows `for`: inside it `of` is the for-of separator, not an identifier.
    for_header: bool,
    /// A `{` that opened a statement block (not an object literal).
    block: bool,
    /// A function parameter list: `Some(true)` for a declaration, `Some(false)` for an expression.
    function_decl: Option<bool>,
    /// A `=` appeared inside this `for` header, so `of` there is an identifier, not the separator.
    for_assign: bool,
    /// The `in`/`of` separator has already been seen in this `for` header.
    for_separator: bool,
    /// The header is still reading its binding, and how deep a destructuring pattern is open.
    binding_start: bool,
    binding_depth: usize,
    binding_done: bool,
}

struct Scan {
    chars: Vec<char>,
    at: usize,
    line: u32,
    column: u32,
    mode: Mode,
    /// The mode a template literal returns to when its closing backtick is read.
    template_return: Vec<Mode>,
    open: Vec<Open>,
    /// Where the current string, comment or regex started.
    opened_at: (u32, u32),
    /// The template's own opening location, restored after each `${…}`.
    template_opened: Vec<(u32, u32)>,
    /// The last character that was not whitespace and not part of a comment, for the `/`
    /// regular-expression heuristic.
    previous: Option<char>,
    /// Whether the last significant character ended an expression (`a`, `)`, `"…"`), so a `/`
    /// after it divides rather than starting a regular expression.
    ends_expression: bool,
    /// [`ends_expression`](Self::ends_expression) as it stood before the last significant
    /// character, so a postfix `++`/`--` can tell `a++ / b` from `a + +b`.
    ends_before_previous: bool,
    /// The last significant character closed a postfix `++`/`--`: `a++ / b` divides.
    postfix: bool,
    /// Index of the last significant character in `chars`, so two operators are combined only
    /// when they are adjacent: whitespace or a comment between them keeps `previous` but means
    /// `a + + /x/`, not `a++ / x` (the second `+` is unary, and the slash starts an expression).
    previous_at: Option<usize>,
    /// The run of identifier characters ending at `previous`, so a keyword can be recognised.
    word: String,
    /// Whether the previous slash was a division operator (not a regex terminator).
    slash_operator: bool,
    /// The identifier that ended before `word` (for `for await`), and whether it was a property.
    prev_word: String,
    prev_word_property: bool,
    /// `word` follows a `.`, so it is a property name and never an expression keyword.
    word_property: bool,
    /// Whitespace was seen since the last identifier character: the next one starts a new word.
    word_gap: bool,
    /// The last significant character closed a control condition's `)`.
    after_control: bool,
    /// The last significant character closed a statement block, so a `/` starts a statement.
    after_statement: bool,
    /// The last significant character closed a function's parameter list: `Some(true)` for a
    /// declaration, `Some(false)` for an expression.
    after_function: Option<bool>,
    /// A `function` keyword is waiting for its parameter list.
    pending_function: Option<bool>,
    /// A newline has been seen since the last significant character (automatic semicolon).
    newline: bool,
    /// The current word started after a newline, and whether the token before it ended an value.
    word_newline: bool,
    word_ends_expression: bool,
    /// How many `for` headers are open, and the stack index of the innermost.
    for_headers: usize,
    for_open: Vec<usize>,
    /// The next word starts a statement (start of input, or after `;`/a block).
    statement_start: bool,
    saw_code: bool,
}

/// Checks `code` for balanced strings, comments and brackets, and for being non-empty.
///
/// The check is deliberately conservative: it never accepts an unterminated string, comment or
/// bracket, and it does not claim a script to be valid TypeScript. A regular-expression literal
/// is recognised by the character before its slash, as JavaScript's grammar does; the one case
/// that is ambiguous (`a / b / c` read as a regex) never rejects working code.
pub fn check(code: &str) -> Result<(), SyntaxError> {
    if code.chars().count() > super::MAX_CODE_CHARS {
        return Err(SyntaxError::new(format!("the script is longer than the {}-character Office Scripts limit", super::MAX_CODE_CHARS), 1, 1));
    }
    let mut s = Scan {
        chars: code.chars().collect(),
        at: 0,
        line: 1,
        column: 1,
        mode: Mode::Normal,
        template_return: Vec::new(),
        open: Vec::new(),
        opened_at: (1, 1),
        template_opened: Vec::new(),
        previous: None,
        ends_expression: false,
        ends_before_previous: false,
        postfix: false,
        previous_at: None,
        word: String::new(),
        slash_operator: false,
        prev_word: String::new(),
        prev_word_property: false,
        word_property: false,
        word_gap: false,
        after_control: false,
        after_statement: false,
        after_function: None,
        pending_function: None,
        newline: false,
        word_newline: false,
        word_ends_expression: false,
        for_headers: 0,
        for_open: Vec::new(),
        statement_start: true,
        saw_code: false,
    };
    s.run()?;
    if !s.saw_code {
        return Err(SyntaxError::new("the script is empty", 1, 1));
    }
    Ok(())
}

impl Scan {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn peek_next(&self) -> Option<char> {
        self.chars.get(self.at.saturating_add(1)).copied()
    }

    /// Remembers the last significant character and the identifier it ends, for the `/` heuristic.
    /// Ends the identifier being read: a `function` keyword remembers whether it starts a
    /// declaration, and ordinary words end the statement-start context.
    fn end_word(&mut self) {
        if self.word.is_empty() {
            return;
        }
        let word = std::mem::take(&mut self.word);
        if word == "function" && !self.word_property {
            self.pending_function = Some(self.statement_start || (self.word_newline && self.word_ends_expression));
        }
        if let Some(open) = self.for_open.last().and_then(|i| self.open.get_mut(*i)) {
            if !(matches!(word.as_str(), "for" | "const" | "let" | "var") && !self.word_property && open.binding_start && open.binding_depth == 0) {
                if open.binding_start && open.binding_depth == 0 {
                    // The first binding identifier (which may itself be named `of`).
                    open.binding_start = false;
                    open.binding_done = true;
                } else if !self.word_property
                    && matches!(word.as_str(), "in" | "of")
                    && open.binding_done
                    && open.binding_depth == 0
                    && !open.for_assign
                    && !open.for_separator
                {
                    open.for_separator = true;
                }
            }
        }
        if !matches!(word.as_str(), "export" | "default" | "async" | "break" | "continue" | "return" | "throw" | "debugger") {
            self.statement_start = false;
        }
        self.prev_word = word.clone();
        self.prev_word_property = self.word_property;
    }

    fn note(&mut self, c: char) {
        // A function's return type (`): void {`) keeps the declaration context until the body.
        if !matches!(c, ')' | ':' | '<' | '>' | '[' | ']' | '.' | '?') && !c.is_alphanumeric() && !matches!(c, '_' | '$') {
            self.after_function = None;
        }
        let newline = std::mem::replace(&mut self.newline, false);
        let starts_word = (self.word.is_empty() || self.word_gap) && (c.is_alphanumeric() || c == '_' || c == '$');
        let property = starts_word && self.previous == Some('.');
        // `++`/`--` is postfix when it follows something that ends an expression (`a++`): the pair
        // then ends one too, so `a++ / b` divides. After an operator it is unary (`a + +b`), which
        // starts an expression.
        // A third `+`/`-` after a postfix pair is a binary operator again (`a++ + /x/`): only the
        // pair that closes the increment ends an expression. The two halves must be adjacent:
        // whitespace or a comment between them makes the second one unary (`a + + /x/`).
        let here = self.at.saturating_sub(1);
        let adjacent = self.previous_at.is_some_and(|at| at.saturating_add(1) == here);
        let doubled = adjacent && matches!(c, '+' | '-') && !self.postfix && self.previous == Some(c) && self.ends_before_previous;
        // TypeScript's postfix non-null assertion (`value!`) ends an expression; a prefix `!`
        // (including after `return`) does not.
        let keyword_before = matches!(
            self.word.as_str(),
            "return" | "typeof" | "case" | "delete" | "void" | "in" | "new" | "throw" | "else" | "do" | "instanceof" | "yield" | "await"
        );
        let postfix_bang = c == '!' && self.ends_expression && !keyword_before && !self.after_control;
        let ends_before = self.ends_expression;
        self.previous_at = Some(here);
        self.ends_before_previous = self.ends_expression;
        self.ends_expression = c.is_alphanumeric() || matches!(c, '_' | '$' | ')' | ']' | '}' | '`' | '\'' | '"' | '/') || doubled || postfix_bang;
        self.postfix = doubled;
        self.previous = Some(c);
        if c != ')' {
            self.after_control = false;
        }
        if c != '}' {
            self.after_statement = false;
        }
        if c.is_alphanumeric() || c == '_' || c == '$' {
            if self.word_gap || self.word.is_empty() {
                self.end_word();
                self.word_gap = false;
                self.word_property = property;
                self.word_newline = newline;
                self.word_ends_expression = ends_before;
            }
            self.word.push(c);
        } else {
            self.end_word();
            self.word_property = false;
            self.word_gap = false;
        }
        if c == '='
            && self.for_headers > 0
            && let Some(open) = self.open.last_mut().filter(|o| o.for_header)
        {
            open.for_assign = true;
        }
        if matches!(c, ';' | '{') {
            self.statement_start = true;
        } else if !(c.is_alphanumeric() || c == '_' || c == '$') && c != '}' {
            self.statement_start = false;
        }
    }

    /// Consumes the current character, keeping line and column.
    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at = self.at.saturating_add(1);
        if c == '\n' {
            self.newline = true;
            self.line = self.line.saturating_add(1);
            self.column = 1;
        } else {
            self.column = self.column.saturating_add(1);
        }
        Some(c)
    }

    fn run(&mut self) -> Result<(), SyntaxError> {
        while let Some(c) = self.peek() {
            match self.mode {
                Mode::Normal => self.normal(c)?,
                Mode::LineComment => {
                    self.bump();
                    if c == '\n' || c == '\r' {
                        self.mode = Mode::Normal;
                    }
                }
                Mode::BlockComment => {
                    self.bump();
                    if c == '*' && self.peek() == Some('/') {
                        self.bump();
                        self.mode = Mode::Normal;
                    }
                }
                Mode::Single | Mode::Double => {
                    self.bump();
                    if c == '\\' {
                        // A line continuation may be backslash-CRLF; consume both characters.
                        if self.peek() == Some('\r') {
                            self.bump();
                            if self.peek() == Some('\n') {
                                self.bump();
                            }
                        } else {
                            self.bump();
                        }
                    } else if (self.mode == Mode::Single && c == '\'') || (self.mode == Mode::Double && c == '"') {
                        self.mode = Mode::Normal;
                        self.note(c);
                    } else if c == '\n' {
                        return Err(SyntaxError::new("unterminated string", self.opened_at.0, self.opened_at.1));
                    }
                }
                Mode::Template => {
                    if c == '`' {
                        self.bump();
                        self.mode = self.template_return.pop().unwrap_or(Mode::Normal);
                        self.note('`');
                    } else if c == '\\' {
                        self.bump();
                        self.bump();
                    } else if c == '$' && self.peek_next() == Some('{') {
                        let (line, column) = (self.line, self.column);
                        self.bump();
                        self.bump();
                        self.template_opened.push(self.opened_at);
                        self.open.push(Open {
                            ch: '{',
                            line,
                            column,
                            template: true,
                            return_mode: Mode::Template,
                            control: false,
                            for_header: false,
                            block: false,
                            function_decl: None,
                            for_assign: false,
                            for_separator: false,
                            binding_start: false,
                            binding_depth: 0,
                            binding_done: false,
                        });
                        self.mode = Mode::Normal;
                        self.note('{');
                    } else {
                        self.bump();
                    }
                }
                Mode::Regex => {
                    self.bump();
                    if c == '\\' {
                        self.bump();
                    } else if c == '[' {
                        self.regex_class()?;
                    } else if c == '/' {
                        self.mode = Mode::Normal;
                        self.slash_operator = false;
                        self.note('/');
                    } else if c == '\n' {
                        return Err(SyntaxError::new("unterminated regular expression", self.opened_at.0, self.opened_at.1));
                    }
                }
            }
        }
        self.finish()
    }

    /// Skips to the end of a `[…]` character class inside a regex literal.
    fn regex_class(&mut self) -> Result<(), SyntaxError> {
        while let Some(c) = self.peek() {
            self.bump();
            match c {
                '\\' => {
                    self.bump();
                }
                ']' => return Ok(()),
                '\n' => return Err(SyntaxError::new("unterminated regular expression", self.opened_at.0, self.opened_at.1)),
                _ => {}
            }
        }
        Err(SyntaxError::new("unterminated regular expression", self.opened_at.0, self.opened_at.1))
    }

    fn normal(&mut self, c: char) -> Result<(), SyntaxError> {
        let (line, column) = (self.line, self.column);
        match c {
            '/' if self.peek_next() == Some('/') => {
                self.bump();
                self.bump();
                self.mode = Mode::LineComment;
                // A comment is a word boundary, but it does not erase the word before it:
                // `return/*gap*/ /"/` still classifies that slash as a regex.
                self.word_gap = true;
            }
            '/' if self.peek_next() == Some('*') => {
                self.bump();
                self.bump();
                self.mode = Mode::BlockComment;
                self.opened_at = (line, column);
                self.word_gap = true;
            }
            '/' if regex_starts(
                self.previous,
                &self.word,
                self.postfix || (self.previous == Some('!') && self.ends_expression),
                self.after_control || self.after_statement,
                self.word_property,
                self.slash_operator,
                self.word == "of" && self.for_open.last().and_then(|i| self.open.get(*i)).is_some_and(|o| !o.for_assign && !o.for_separator),
            ) =>
            {
                if self.word == "of"
                    && let Some(open) = self.for_open.last().and_then(|i| self.open.get_mut(*i))
                    && !open.for_assign
                {
                    open.for_separator = true;
                }
                self.bump();
                self.mode = Mode::Regex;
                self.opened_at = (line, column);
            }
            '\'' | '"' => {
                let mode = if c == '\'' { Mode::Single } else { Mode::Double };
                self.bump();
                self.mode = mode;
                self.opened_at = (line, column);
            }
            '`' => {
                self.bump();
                self.template_return.push(Mode::Normal);
                self.mode = Mode::Template;
                self.opened_at = (line, column);
            }
            '(' | '[' | '{' => {
                let function_decl = if c == '(' {
                    if self.word == "function" && !self.word_property { Some(self.statement_start) } else { self.pending_function.take() }
                } else {
                    None
                };
                self.bump();
                let control = c == '(' && !self.word_property && matches!(self.word.as_str(), "if" | "while" | "for" | "with");
                let for_header = c == '('
                    && !self.word_property
                    && (self.word == "for" || (self.word == "await" && self.prev_word == "for" && !self.prev_word_property));
                let statement_body = self.previous.is_none_or(|p| matches!(p, ')' | ';' | '{' | '}'))
                    || matches!(self.word.as_str(), "else" | "do" | "try" | "finally");
                let block = c == '{' && (self.after_function == Some(true) || (self.after_function != Some(false) && statement_body));
                if for_header {
                    self.for_headers += 1;
                    self.for_open.push(self.open.len());
                } else if matches!(c, '[' | '{')
                    && let Some(header) = self.for_open.last().and_then(|i| self.open.get_mut(*i))
                {
                    if header.binding_start && header.binding_depth == 0 {
                        header.binding_start = false;
                        header.binding_depth = 1;
                    } else if header.binding_depth > 0 {
                        header.binding_depth += 1;
                    }
                }
                self.open.push(Open {
                    ch: c,
                    line,
                    column,
                    template: false,
                    return_mode: Mode::Normal,
                    control,
                    for_header,
                    block,
                    function_decl,
                    for_assign: false,
                    for_separator: false,
                    binding_start: for_header,
                    binding_depth: 0,
                    binding_done: false,
                });
                self.saw_code = true;
                self.note(c);
                self.pending_function = None;
            }
            ')' | ']' | '}' => {
                self.bump();
                self.saw_code = true;
                let (control, block) = self.close(c, line, column)?;
                self.note(c);
                self.after_control = c == ')' && control;
                // Only a statement block ends a statement; `{} / 2` is an object literal followed
                // by a division, so a regex must not start there.
                self.after_statement = c == '}' && block;
            }
            _ => {
                self.bump();
                if c.is_whitespace() {
                    // `else return /x/`: whitespace separates two words, so the next identifier
                    // starts a new one instead of joining `elsereturn`.
                    self.word_gap = true;
                } else {
                    self.saw_code = true;
                    if c == '/' {
                        self.slash_operator = true;
                    }
                    self.note(c);
                }
            }
        }
        Ok(())
    }

    fn close(&mut self, c: char, line: u32, column: u32) -> Result<(bool, bool), SyntaxError> {
        // End the word before the closing delimiter changes the binding depth: an `of` that is
        // the binding (`{a: of}`) must be read while its destructuring pattern is still open.
        self.end_word();
        let Some(top) = self.open.pop() else {
            return Err(SyntaxError::new(format!("`{c}` closes nothing"), line, column));
        };
        let expected = match top.ch {
            '(' => ')',
            '[' => ']',
            _ => '}',
        };
        if expected != c {
            return Err(SyntaxError::new(format!("`{}` is closed by `{c}`", top.ch), line, column));
        }
        if top.template {
            self.mode = top.return_mode;
            self.opened_at = self.template_opened.pop().unwrap_or(self.opened_at);
            self.note('}');
        }
        if top.for_header {
            self.for_headers = self.for_headers.saturating_sub(1);
            self.for_open.pop();
        } else if !top.template
            && matches!(c, ']' | '}')
            && let Some(header) = self.for_open.last().and_then(|i| self.open.get_mut(*i))
            && header.binding_depth > 0
        {
            header.binding_depth -= 1;
            if header.binding_depth == 0 {
                header.binding_done = true;
            }
        }
        self.after_function = if c == ')' { top.function_decl } else { None };
        if c == '}' {
            self.statement_start = top.block;
        }
        Ok((top.ch == '(' && top.control, c == '}' && top.block))
    }

    fn finish(&mut self) -> Result<(), SyntaxError> {
        match self.mode {
            Mode::Single | Mode::Double => {
                return Err(SyntaxError::new("unterminated string", self.opened_at.0, self.opened_at.1));
            }
            Mode::Template => {
                return Err(SyntaxError::new("unterminated template literal", self.opened_at.0, self.opened_at.1));
            }
            Mode::Regex => {
                return Err(SyntaxError::new("unterminated regular expression", self.opened_at.0, self.opened_at.1));
            }
            Mode::BlockComment => {
                return Err(SyntaxError::new("unterminated comment", self.opened_at.0, self.opened_at.1));
            }
            Mode::Normal | Mode::LineComment => {}
        }
        if let Some(top) = self.open.last() {
            return Err(SyntaxError::new(format!("`{}` is never closed", top.ch), top.line, top.column));
        }
        Ok(())
    }
}

/// Whether a `/` after `previous` starts a regular expression rather than a division. The
/// character list is the set of places JavaScript's grammar allows an expression; `postfix` says
/// the `+`/`-` before the slash closed `a++`/`a--`, which ends an expression rather than starting
/// one.
fn regex_starts(
    previous: Option<char>,
    word: &str,
    postfix: bool,
    after_control: bool,
    word_property: bool,
    slash_operator: bool,
    of_in_for: bool,
) -> bool {
    if postfix || word_property {
        return false;
    }
    if previous == Some('/') && slash_operator {
        return true;
    }
    if after_control || of_in_for {
        return true;
    }
    match previous {
        None => true,
        Some(c) => {
            // A keyword is followed by an expression, so `/` starts a regular expression:
            // `return /"/.test(s)`, `typeof /x/`.
            "([{=,:;!&|?+-*%<>~^".contains(c)
                || matches!(
                    word,
                    "return" | "typeof" | "case" | "delete" | "void" | "in" | "new" | "throw" | "else" | "do" | "instanceof" | "yield" | "await"
                )
        }
    }
}

/// Rejects names that are empty, only whitespace, too long, or hold control characters.
pub(crate) fn check_name(name: &str) -> Result<&str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("a script needs a name".into());
    }
    if trimmed.chars().count() > super::MAX_NAME_CHARS {
        return Err(format!("a script name can be at most {} characters long", super::MAX_NAME_CHARS));
    }
    if trimmed.chars().any(char::is_control) {
        return Err("a script name can't hold control characters".into());
    }
    Ok(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_control_condition_and_a_property_keyword_still_divide_or_start_a_regex() {
        // `if (...)` is followed by a statement, so `/"/` is a regex literal there.
        assert!(check("function main() { if (true) /\"/.test(\"x\"); }").is_ok());
        // A prefix negation after a control condition stays a prefix, not a postfix assertion.
        assert!(check("function main() { if (true) !/\"/.test(\"x\"); }").is_ok());
        // An expression parenthesis is followed by division, and a property named like a keyword
        // (`x.of`) is not an expression keyword.
        assert!(check("function main() { const d = (1 + 2) / 2; const x = {of: 4}; const n = x.of / 2; }").is_ok());
        // A method named `if` is a property call, not a control condition.
        assert!(check("function main() { const x = {if() { return 4; }}; const n = x.if() / 2; }").is_ok());
        // An identifier named `of` is not the keyword, even across a comment.
        assert!(check("const of = 4; function main() { const n = of/*gap*/ / 2; }").is_ok());
        // In a for-of header `of` separates the binding from an iterable expression.
        assert!(check("function main(){ for (const s of /\"/.exec(\"x\") || []) {} }").is_ok());
        // A statement block may be followed by a regex statement.
        assert!(check("function main(){ if(true) {} /\"/.test(\"x\"); }").is_ok());
        // An object literal is an expression, so a following slash divides.
        assert!(check("function main(){ const n = {} / 2; }").is_ok());
        // An anonymous function body is an expression too.
        assert!(check("function main(){ const n = function() {} / 2; }").is_ok());
        assert!(check("async function main(){ const of = 4; obj.for(await(of / 2)); }").is_ok());
        // `for await` is a for header, and prefix ! after return starts a regex.
        assert!(check("async function main() { for await (const s of /\"/.exec(\"x\") || []) {} }").is_ok());
        assert!(check("function main(){ return !/\"/.test('x'); }").is_ok());
        // CR and CRLF end a line comment too.
        assert!(check("function main(){// x\rreturn 1;\r}").is_ok());
        // A property's non-null assertion is postfix too.
        assert!(check("function main(){ const obj={value:4}; const n=obj.value! / 2; }").is_ok());
        // A division operator followed by a regex operand; a completed regex divides too.
        assert!(check("function main(){ const n = 1 / /\"/.test(\"x\"); }").is_ok());
        assert!(check("function main(){ const n = /x/ / 2; }").is_ok());
        // A postfix non-null assertion is followed by a division, not a regex.
        assert!(check("function main(){ const n = value! / 2; }").is_ok());
        // A return type does not end the declaration context.
        assert!(check("function main(): void {} /\"/.test(\"x\");").is_ok());
        // A default-exported function is a declaration, so a following regex is a statement,
        // even with a comment in its header.
        assert!(check("function main() {}\nexport default function() {}\n/\"/.test(\"x\");").is_ok());
        assert!(check("function main() {}\nexport default /*gap*/ function() {}\n/\"/.test(\"x\");").is_ok());
        // A function inside the default export expression still divides.
        assert!(check("function main() {}\nexport default typeof function() {} / 2;").is_ok());
        // A named or generator function expression still divides.
        assert!(check("function main(){ const n = function g() {} / 2; }").is_ok());
        assert!(check("function main(){ const n = function* g() {} / 2; }").is_ok());
        // A comment containing an opener is still one comment in the header.
        assert!(check("function main(){}\nexport default /* a /* b */ function() {}\n/\"/.test(\"x\");").is_ok());
        // `//` inside a string is not a comment.
        assert!(check("function main() {} const url = \"https://example.com\"; export default function() {}\n/\"/.test(\"x\");").is_ok());
        // An identifier named `of` in a for initializer divides.
        assert!(check("function main(){ for (let i = of / 2; i < 3; i++) {} }").is_ok());
        // A separator inside `in`'s iterable is an identifier, and a binding default is not a
        // classic-for assignment.
        assert!(check("function main(){ for (const [x = 1] of /\"/.exec(\"x\") || []) {} }").is_ok());
        assert!(check("function main(){ for (x in of / 2) {} }").is_ok());
        // Automatic semicolon insertion keeps a following `function` a declaration.
        assert!(check("const x = 1\nfunction main() {}\n/\"/.test(\"x\");").is_ok());
        // A property named `in` is not the separator, and the real `of` starts a regex.
        assert!(check("function main(){ const obj = {}; for (obj.in of /\"/.exec(\"x\") || []) {} }").is_ok());
        // An `of` inside the iterable is an identifier after the separator was consumed.
        assert!(check("function main(){ for (const x of [of / 2]) {} }").is_ok());
        // A newline between `=` and a named function keeps it an expression.
        assert!(check("function main(){ const f =\nfunction g() {} / 2; }").is_ok());
        // A binding named `of` is not the separator; the second `of` is.
        assert!(check("function main(){ for (const of of /\"/.exec(\"x\") || []) {} }").is_ok());
        // A property named `const`, an empty binding pattern, and a destructured `of`.
        assert!(check("function main(){ for (obj.const of [of / 2]) {} }").is_ok());
        // A property call named `for` is not a for header.
        assert!(check("function main(){ const obj = { for(x: number) { return x; } }; const of = 4; obj.for(of / 2); }").is_ok());
        assert!(check("function main(){ for (const [] of [[of / 2]]) {} }").is_ok());
        assert!(check("function main(){ for (const {a: of} of /\"/.exec(\"x\") || []) {} }").is_ok());
        // An object initializer closes an expression, so the next line's function is a declaration.
        assert!(check("const x = {}\nfunction main() {}\n/\"/.test(\"x\");").is_ok());
    }

    #[test]
    fn a_comment_separates_keyword_words() {
        // `else/*gap*/return` is valid JavaScript; the comment must not join the two words.
        assert!(check("function main() { if (false) {} else/*gap*/return /\"/.test(\"x\"); }").is_ok());
        // The word before the comment still classifies the slash after it.
        assert!(check("function main(){ return/*gap*/ /\"/.test(\"x\"); }").is_ok());
    }

    #[test]
    fn a_keyword_after_whitespace_is_still_a_keyword() {
        ok("function main() { if (a) {} else return /\"/.test(s); }");
        ok("function main() { yield await /a/; }");
    }

    #[test]
    fn division_after_a_postfix_increment_is_not_a_regex() {
        // `a++ / b` is a division: the `+` before the slash closes a postfix increment, so the
        // slash must not open a regular expression (which would run to the end of the line).
        ok("function main() { let a = 1; let b = a++ / 2; }");
        ok("function main() { let a = 1; let b = a-- / 2; }");
        ok("function main() { let i = 0; const r = i++ / 2 + i-- / 2; }");
        // The `+` after the increment is a binary operator: the slash after it starts a regex.
        ok("function main() { let a = 1; const hits = a++ + /x/.test(\"x\"); }");
        // Whitespace between the operators makes the second one unary: the slash after it starts
        // a regex, not a division (`a + + /"/.test("x")`).
        ok("function main() { let a = 1; const t = a + + /\"/.test(\"x\"); }");
        // A regex literal after a real operator is still a regex in the same script.
        ok("function main() { const re = /x/; const b = 2 / 1; }");
    }

    #[test]
    fn a_regex_after_a_keyword_is_not_a_string() {
        ok("function main() { return /\"/.test('x'); }");
        ok("const x = typeof /a/;");
        ok("const y = a / b;");
        ok("const z = a / b / c;");
    }

    fn ok(code: &str) {
        assert_eq!(check(code), Ok(()), "{code}");
    }

    fn line(code: &str) -> u32 {
        match check(code) {
            Ok(()) => panic!("expected an error for {code}"),
            Err(e) => e.line,
        }
    }

    #[test]
    fn accepts_ordinary_scripts() {
        ok("function main(workbook: ExcelScript.Workbook) {\n  workbook.getActiveWorksheet().getRange(\"A1\").setValue(1);\n}");
        ok("const x = a / b / c;");
        ok("const re = /[\"']+/g;");
        ok("const t = `a ${b + `c ${d}`} e`;");
        ok("// only a comment is not enough, but this line is code\nconsole.log(1);");
        ok("if (a < b) { /* } */ }");
    }

    #[test]
    fn rejects_unbalanced_brackets_with_the_opening_line() {
        assert_eq!(line("function main() {\n  if (true) {\n"), 2);
        assert_eq!(line("const a = (1 + 2;\n"), 1);
        assert_eq!(line("]\n"), 1);
        assert_eq!(line("const a = (1 + 2];\n"), 1);
    }

    #[test]
    fn rejects_unterminated_literals_and_comments() {
        assert_eq!(line("const a = \"x;\n"), 1);
        assert_eq!(line("const a = `x;\n"), 1);
        assert_eq!(line("/* x\n"), 1);
        assert_eq!(line("const a = /x;\n"), 1);
    }

    #[test]
    fn rejects_empty_and_comment_only_scripts() {
        assert!(check("").is_err());
        assert!(check("   \n\t").is_err());
        assert!(check("// nothing\n/* here */").is_err());
    }

    #[test]
    fn caps_length() {
        let long = "a".repeat(super::super::MAX_CODE_CHARS + 1);
        assert!(check(&long).is_err());
    }

    #[test]
    fn names_are_trimmed_and_bounded() {
        assert_eq!(check_name("  Band  "), Ok("Band"));
        assert!(check_name("").is_err());
        assert!(check_name("   ").is_err());
        assert!(check_name("a\nb").is_err());
        assert!(check_name(&"a".repeat(super::super::MAX_NAME_CHARS + 1)).is_err());
    }
}
