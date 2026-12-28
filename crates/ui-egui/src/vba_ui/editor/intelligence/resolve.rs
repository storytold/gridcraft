//! Conservative lexical type resolution. No host queries, getters, constructors or macro calls.
use super::{Module, Symbol, draft_type, host_members, scope_at};
use std::ops::Range;
pub(super) const MAX_SCAN: usize = 256 * 1024;
const MAX_TOKENS: usize = 16_384;
const MAX_DEPTH: usize = 32;
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    Name(String),
    Literal,
    Dot,
    Open,
    Close,
    Comma,
    Named,
    Break,
    Other,
}
#[derive(Clone, Debug)]
pub(super) struct Token {
    pub kind: Kind,
    pub at: Range<usize>,
}
impl Token {
    pub fn name(&self) -> Option<&str> {
        if let Kind::Name(n) = &self.kind { Some(n) } else { None }
    }
    pub fn is(&self, name: &str) -> bool {
        self.name().is_some_and(|n| n.eq_ignore_ascii_case(name))
    }
}
pub(super) struct Lexed {
    pub tokens: Vec<Token>,
    pub comment: bool,
}
pub(super) fn lex(source: &str) -> Option<Lexed> {
    if source.len() > MAX_SCAN {
        return None;
    }
    let mut tokens: Vec<Token> = Vec::new();
    let mut at = 0;
    let mut comment = false;
    while let Some(c) = source.get(at..)?.chars().next() {
        if tokens.len() >= MAX_TOKENS {
            return None;
        }
        let start = at;
        at += c.len_utf8();
        let kind = match c {
            '\r' | '\n' => {
                comment = false;
                if c == '\r' && source.get(at..)?.starts_with('\n') {
                    at += 1;
                }
                if tokens.last().is_some_and(|t| {
                    t.is("_") && t.at.start > 0 && source.get(..t.at.start).and_then(|s| s.chars().next_back()).is_some_and(char::is_whitespace)
                }) {
                    tokens.pop();
                    continue;
                }
                Kind::Break
            }
            _ if comment => continue,
            '\'' => {
                comment = true;
                continue;
            }
            '"' => {
                while let Some(q) = source.get(at..)?.chars().next() {
                    at += q.len_utf8();
                    if q == '"' {
                        if source.get(at..)?.starts_with('"') {
                            at += 1;
                        } else {
                            break;
                        }
                    }
                }
                Kind::Literal
            }
            c if c.is_whitespace() => continue,
            c if c.is_ascii_digit() => {
                while let Some(ch) =
                    source.get(at..)?.chars().next().filter(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '%' | '&' | '#' | '@' | '!'))
                {
                    at += ch.len_utf8();
                }
                Kind::Literal
            }
            '.' => Kind::Dot,
            '(' => Kind::Open,
            ')' => Kind::Close,
            ',' => Kind::Comma,
            ':' => {
                if source.get(at..)?.starts_with('=') {
                    at += 1;
                    Kind::Named
                } else {
                    Kind::Break
                }
            }
            c if c.is_alphabetic() || c == '_' => {
                while let Some(ch) = source.get(at..)?.chars().next().filter(|ch| super::ident(*ch)) {
                    at += ch.len_utf8();
                    if at - start > 1024 {
                        return None;
                    }
                }
                if source.get(at..)?.starts_with('$') {
                    at += 1;
                }
                let name = source.get(start..at)?;
                if name.eq_ignore_ascii_case("Rem") && tokens.last().is_none_or(|t| t.kind == Kind::Break || t.is("Then") || t.is("Else")) {
                    comment = true;
                    continue;
                }
                Kind::Name(name.into())
            }
            _ => Kind::Other,
        };
        tokens.push(Token { kind, at: start..at });
    }
    Some(Lexed { tokens, comment })
}
/// Start of a member chain ending at end. Calls may contain strings, spaces and nested arguments.
pub(super) fn chain_start(ts: &[Token], end: usize) -> Option<usize> {
    fn atom(ts: &[Token], mut end: usize, depth: usize) -> Option<usize> {
        if depth > MAX_DEPTH {
            return None;
        }
        if ts.get(end.checked_sub(1)?)?.kind == Kind::Close {
            let mut level = 1usize;
            end -= 1;
            while level > 0 {
                end = end.checked_sub(1)?;
                match ts.get(end)?.kind {
                    Kind::Close => {
                        level += 1;
                        if level > MAX_DEPTH {
                            return None;
                        }
                    }
                    Kind::Open => level -= 1,
                    _ => {}
                }
            }
        }
        let start = end.checked_sub(1)?;
        ts.get(start)?.name()?;
        if start > 0 && ts.get(start - 1)?.kind == Kind::Dot {
            if start == 1 || ts.get(start - 2).is_some_and(|t| matches!(t.kind, Kind::Break | Kind::Other | Kind::Open | Kind::Comma | Kind::Named)) {
                return Some(start - 1);
            }
            return atom(ts, start - 1, depth + 1);
        }
        Some(start)
    }
    atom(ts, end, 0)
}
pub(super) fn receiver(source: &str) -> Option<String> {
    let l = lex(source)?;
    let end = l.tokens.len();
    if end == 0 {
        return Some(String::new());
    }
    let Some(start) = chain_start(&l.tokens, end) else {
        return l
            .tokens
            .last()
            .is_some_and(|t| matches!(t.kind, Kind::Break | Kind::Other | Kind::Open | Kind::Comma | Kind::Named))
            .then(String::new);
    };
    Some(source.get(l.tokens.get(start)?.at.start..l.tokens.last()?.at.end)?.into())
}
#[derive(Clone, Debug)]
pub(super) struct Type {
    pub name: String,
    pub local: bool,
    array: bool,
    callable: bool,
}
impl Type {
    fn new(name: &str) -> Self {
        Self { name: name.into(), local: false, array: false, callable: false }
    }
}
fn symbol_type(s: &Symbol) -> Type {
    Type {
        name: s.ty.clone(),
        local: false,
        array: s.signature.contains("() As "),
        callable: matches!(s.kind.as_str(), "Sub" | "Function" | "Property Get" | "Declare"),
    }
}
fn current<'a>(ms: &'a [Module], name: &str) -> Option<&'a Module> {
    ms.iter().find(|m| m.name.eq_ignore_ascii_case(name))
}
fn root(ms: &[Module], active: &str, source: &str, caret: usize, name: &str) -> Option<Type> {
    if name.eq_ignore_ascii_case("Me") {
        current(ms, active).filter(|m| m.kind != super::super::Kind::Standard)?;
        let mut t = Type::new(active);
        t.local = true;
        return Some(t);
    }
    let line = source.chars().take(caret).filter(|c| *c == '\n').count() + 1;
    let scope = scope_at(source, line);
    if let Some(ty) = draft_type(source, line, name, &scope) {
        let mut t = Type::new(&ty);
        // A draft array declaration is verified lexically, without evaluating its bounds.
        let ls = lex(source.get(..super::byte_at(source, caret))?)?;
        let mut start = 0;
        for end in 0..=ls.tokens.len() {
            if end < ls.tokens.len() && ls.tokens.get(end).is_some_and(|t| t.kind != Kind::Break) {
                continue;
            }
            let statement = ls.tokens.get(start..end)?;
            start = end + 1;
            if statement
                .first()
                .is_some_and(|t| ["Dim", "Static", "Public", "Private", "Friend", "Sub", "Function", "Property"].iter().any(|k| t.is(k)))
            {
                for pair in statement.windows(2) {
                    if pair.first().is_some_and(|t| t.is(name)) && pair.get(1).is_some_and(|t| t.kind == Kind::Open) {
                        t.array = true;
                    }
                }
            }
        }
        return Some(t);
    }
    if let Some(m) = current(ms, active).filter(|m| m.source == source) {
        for wanted in [&scope, ""] {
            if let Some(s) = m.symbols.iter().find(|s| s.name.eq_ignore_ascii_case(name) && s.scope.eq_ignore_ascii_case(wanted)) {
                return Some(symbol_type(s));
            }
        }
    }
    if let Some(m) = current(ms, active).filter(|m| m.source != source) {
        if let Some(s) = super::signature::draft_signatures(source).into_iter().find(|s| s.name.eq_ignore_ascii_case(name)) {
            let mut t = Type::new(&s.result);
            t.callable = true;
            return Some(t);
        }
        // Saved declarations are not used to infer a variable changed in an unsaved draft.
        let _ = m;
    }
    if let Some(m) = current(ms, name).filter(|m| m.kind == super::super::Kind::Standard) {
        let mut ty = Type::new(&m.name);
        ty.local = m.name.eq_ignore_ascii_case(active);
        return Some(ty);
    }
    let mut found = None;
    for m in ms.iter().filter(|m| m.kind == super::super::Kind::Standard && !m.name.eq_ignore_ascii_case(active)) {
        for s in m.symbols.iter().filter(|s| s.public && s.scope.is_empty() && s.name.eq_ignore_ascii_case(name)) {
            if found.is_some() {
                return None;
            }
            found = Some(symbol_type(s));
        }
    }
    if found.is_some() {
        return found;
    }
    let mut ty = match name.to_ascii_lowercase().as_str() {
        "application" => Type::new("Application"),
        "worksheetfunction" => Type::new("WorksheetFunction"),
        "thisworkbook" | "activeworkbook" => Type::new("Workbook"),
        "workbooks" => Type::new("Workbooks"),
        "chartobjects" => Type::new("ChartObjects"),
        "names" => Type::new("Names"),
        "activesheet" => Type::new("Worksheet"),
        "sheets" | "worksheets" => Type::new("Worksheets"),
        "range" | "cells" | "union" | "intersect" => {
            let mut t = Type::new("Range");
            t.callable = true;
            t
        }
        "debug" => Type::new("Debug"),
        "err" => Type::new("Err"),
        _ => return None,
    };
    ty.local = false;
    Some(ty)
}
pub(super) fn member_symbol<'a>(ms: &'a [Module], active: &str, ty: &Type, name: &str) -> Option<&'a Symbol> {
    if let Some(m) = current(ms, &ty.name) {
        return m.symbols.iter().find(|s| s.scope.is_empty() && s.name.eq_ignore_ascii_case(name) && (s.public || ty.local));
    }
    let (owner, record) = ty.name.split_once('.').map(|(o, n)| (Some(o), n)).unwrap_or((None, ty.name.as_str()));
    let mut found = None;
    for m in ms.iter().filter(|m| owner.is_none_or(|o| o.eq_ignore_ascii_case(&m.name))) {
        for s in m.symbols.iter().filter(|s| {
            s.kind == "field"
                && s.scope.eq_ignore_ascii_case(record)
                && s.name.eq_ignore_ascii_case(name)
                && (s.public || m.name.eq_ignore_ascii_case(active))
        }) {
            if found.is_some() {
                return None;
            }
            found = Some(s);
        }
    }
    found
}
fn member(ms: &[Module], active: &str, ty: &Type, name: &str) -> Option<Type> {
    if let Some(s) = member_symbol(ms, active, ty, name) {
        return Some(symbol_type(s));
    }
    host_members(&ty.name).iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, t)| {
        let mut result = Type::new(t);
        result.callable = matches!(
            name.to_ascii_lowercase().as_str(),
            "range"
                | "cells"
                | "offset"
                | "find"
                | "findnext"
                | "findprevious"
                | "specialcells"
                | "addcomment"
                | "newseries"
                | "resize"
                | "item"
                | "rows"
                | "columns"
                | "add"
                | "addshape"
                | "addtextbox"
                | "addcolorscale"
                | "adddatabar"
                | "addiconsetcondition"
                | "addtop10"
                | "addaboveaverage"
                | "adduniquevalues"
                | "characters"
                | "open"
                | "union"
                | "intersect"
                | "address"
                | "addresslocal"
        );
        result
    })
}
fn expression(ms: &[Module], active: &str, source: &str, caret: usize, ts: &[Token], with: Option<&Type>) -> Option<Type> {
    let mut at = 0;
    let mut ty = if ts.first()?.kind == Kind::Dot {
        at = 1;
        with?.clone()
    } else {
        at += 1;
        root(ms, active, source, caret, ts.first()?.name()?)?
    };
    if at == 1 && ts.first()?.kind == Kind::Dot {
        let name = ts.get(at)?.name()?;
        ty = member(ms, active, &ty, name)?;
        at += 1;
    }
    let mut segments = 0;
    while let Some(t) = ts.get(at) {
        segments += 1;
        if segments > 32 {
            return None;
        }
        match t.kind {
            Kind::Open => {
                let mut level = 1usize;
                at += 1;
                while level > 0 {
                    match ts.get(at)?.kind {
                        Kind::Open => {
                            level += 1;
                            if level > MAX_DEPTH {
                                return None;
                            }
                        }
                        Kind::Close => level -= 1,
                        _ => {}
                    }
                    at += 1;
                }
                if ty.array || ty.callable {
                    ty.array = false;
                    ty.callable = false;
                } else {
                    let item = match ty.name.to_ascii_lowercase().as_str() {
                        "workbooks" => Some("Workbook"),
                        "worksheets" => Some("Worksheet"),
                        "names" => Some("Name"),
                        "filters" => Some("Filter"),
                        "comments" => Some("Comment"),
                        "formatconditions" => Some("FormatCondition"),
                        "shapes" => Some("Shape"),
                        "borders" => Some("Border"),
                        "colorscalecriteria" => Some("ColorScaleCriterion"),
                        "iconcriteria" => Some("IconCriterion"),
                        "hyperlinks" => Some("Hyperlink"),
                        "listobjects" => Some("ListObject"),
                        "chartobjects" => Some("ChartObject"),
                        "seriescollection" => Some("Series"),
                        "listrows" => Some("ListRow"),
                        "listcolumns" => Some("ListColumn"),
                        "areas" => Some("Range"),
                        _ => None,
                    }?;
                    ty = Type::new(item);
                }
            }
            Kind::Dot => {
                at += 1;
                let name = ts.get(at)?.name()?;
                ty = member(ms, active, &ty, name)?;
                at += 1;
            }
            _ => return None,
        }
    }
    Some(ty)
}
fn with_stack(ms: &[Module], active: &str, source: &str, caret: usize) -> Option<Vec<Option<Type>>> {
    let prefix = source.get(..super::byte_at(source, caret))?;
    let l = lex(prefix)?;
    let mut stack = Vec::new();
    let mut start = 0;
    for (i, t) in l.tokens.iter().enumerate().filter(|(_, t)| t.kind == Kind::Break) {
        let statement = l.tokens.get(start..i)?;
        start = i + 1;
        if statement.first().is_some_and(|t| t.is("With")) {
            if stack.len() >= MAX_DEPTH {
                return None;
            }
            stack.push(expression(ms, active, source, caret, statement.get(1..)?, stack.last().and_then(Option::as_ref)));
        } else if statement.first().is_some_and(|t| t.is("End")) {
            if statement.get(1).is_some_and(|t| t.is("With")) {
                stack.pop();
            } else if statement.get(1).is_some_and(|t| t.is("Sub") || t.is("Function") || t.is("Property")) {
                stack.clear();
            }
        }
        let _ = t;
    }
    Some(stack)
}
pub(super) fn resolve(ms: &[Module], active: &str, source: &str, caret: usize, receiver: &str) -> Option<Type> {
    let stack = with_stack(ms, active, source, caret)?;
    if receiver.is_empty() {
        return stack.last()?.clone();
    }
    let l = lex(receiver)?;
    expression(ms, active, source, caret, &l.tokens, stack.last().and_then(Option::as_ref))
}
pub(super) fn members(ms: &[Module], active: &str, ty: &Type) -> Vec<(String, String)> {
    let mut result = Vec::new();
    if let Some(m) = current(ms, &ty.name) {
        for s in m.symbols.iter().filter(|s| s.scope.is_empty() && (s.public || ty.local)).take(512) {
            result.push((s.name.clone(), s.signature.clone()));
        }
    } else {
        let (owner, record) = ty.name.split_once('.').map(|(o, n)| (Some(o), n)).unwrap_or((None, ty.name.as_str()));
        for m in ms.iter().filter(|m| owner.is_none_or(|o| o.eq_ignore_ascii_case(&m.name))) {
            for s in m
                .symbols
                .iter()
                .filter(|s| s.kind == "field" && s.scope.eq_ignore_ascii_case(record) && (s.public || m.name.eq_ignore_ascii_case(active)))
                .take(256)
            {
                if result.len() >= 512 {
                    break;
                }
                result.push((s.name.clone(), s.signature.clone()));
            }
        }
        for (n, t) in host_members(&ty.name) {
            if result.len() >= 512 {
                break;
            }
            result.push(((*n).into(), if t.is_empty() { format!("{}.{n}", ty.name) } else { format!("{}.{n} As {t}", ty.name) }));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::super::{
        candidates,
        tests::{project, symbol},
    };
    use super::*;
    fn names(source: &str) -> Vec<String> {
        candidates(&project(), "Module1", source, source.chars().count())
            .map(|(_, items)| items.into_iter().map(|s| s.name).collect())
            .unwrap_or_default()
    }
    #[test]
    fn v24_host_chains_keep_spaces_strings_nested_calls_and_utf8_offsets() {
        for source in [
            "x = Sheets(\"Pedidos 2026\").Range(\"A1\").Offset(1, 0).va",
            r#"x = Range("A1").Find("x").va"#,
            r#"x = Range("A1").SpecialCells(2).va"#,
            "Application.Worksheets.Item(1).Cells(2, 3).va",
            "' ação\nx = ThisWorkbook.Worksheets(Choose(1, \"a,b\", \"c\")).Range(\"A1\").va",
        ] {
            assert!(names(source).iter().any(|s| s == "Value"), "{source}");
        }
        assert!(names("Sub Main()\nDim object As Client\nobject(1).Am").is_empty());
    }
    #[test]
    fn v24_with_nesting_ignores_comments_strings_and_unknown_inner_receivers() {
        let prefix = "Sub Main()\nWith ActiveSheet\n' With Missing\nx=\"End With\"\nWith .Range(\"A1\")\n";
        assert!(names(&format!("{prefix}.va")).contains(&"Value".into()));
        assert!(names(&format!("{prefix}x = .va")).contains(&"Value".into()));
        assert!(names(&format!("{prefix}End With\n.na")).contains(&"Name".into()));
        assert!(names(&format!("{prefix}With Missing\n.va")).is_empty());
        assert!(names(&format!("{prefix}End With\nEnd With\n.va")).is_empty());
        assert!(names("Sub Main()\nWith ActiveSheet\nEnd Sub\nSub Other()\n.na").is_empty());
    }
    #[test]
    fn v24_return_types_udt_fields_and_private_members_resolve_without_getters() {
        let mut ms = project();
        ms[1].symbols.push(symbol("Next", "Property Get", "Client", "", true));
        ms[1].symbols.push(symbol("Address", "Property Get", "Data.Address", "", true));
        ms.push(Module {
            name: "Data".into(),
            kind: super::super::super::Kind::Standard,
            source: String::new(),
            procedures: Vec::new(),
            executable: Vec::new(),
            symbols: vec![symbol("City", "field", "String", "Address", true), symbol("Factory", "Function", "Client", "", true)],
            symbols_truncated: false,
        });
        for (source, wanted) in [
            ("Sub Main()\nDim customer As Client\ncustomer.Next.Next.Am", "Amount"),
            ("Sub Main()\nDim customer As Client\ncustomer.Address.Ci", "City"),
            ("x=Data.Factory().Am", "Amount"),
        ] {
            let result = candidates(&ms, "Module1", source, source.chars().count()).unwrap().1;
            assert!(result.iter().any(|s| s.name == wanted), "{source}");
            assert!(!result.iter().any(|s| s.name == "Hidden"));
        }
        let src = "Sub Main()\nMe.Hi";
        assert!(candidates(&ms, "Client", src, src.chars().count()).unwrap().1.iter().any(|s| s.name == "Hidden"));
        assert!(candidates(&ms, "Module1", src, src.chars().count()).unwrap().1.is_empty());
    }
    #[test]
    fn v24_continuations_array_elements_and_qualified_record_types() {
        let mut ms = project();
        ms.push(Module {
            name: "Data".into(),
            kind: super::super::super::Kind::Standard,
            source: String::new(),
            procedures: Vec::new(),
            executable: Vec::new(),
            symbols: vec![symbol("City", "field", "String", "Address", true)],
            symbols_truncated: false,
        });
        for (source, name) in [
            ("Sub Main()\nDim clients(1 To 2) As Client\nclients(1).Am", "Amount"),
            ("Sub Main()\nDim a As Data.Address\na.Ci", "City"),
            ("With Sheets(\"a\"). _\n Range(\"A1\")\n.va", "Value"),
        ] {
            assert!(candidates(&ms, "Module1", source, source.chars().count()).unwrap().1.iter().any(|s| s.name == name), "{source}");
        }
    }
    #[test]
    fn v24_lexer_bounds_hostile_nesting_and_rem_comments() {
        assert!(lex(&"x".repeat(MAX_SCAN + 1)).is_none());
        assert!(lex(&"a ".repeat(MAX_TOKENS + 1)).is_none());
        assert!(lex("Rem With Fake").unwrap().comment);
        assert!(!lex("x=\"Rem With Fake\"\nRange(\"A1\")").unwrap().comment);
        assert!(names(&format!("Range({}1{}).va", "(".repeat(40), ")".repeat(40))).is_empty());
    }
}
