//! A small, strict XML reader for FILTERXML, written from the W3C XML 1.0 Recommendation (Fifth
//! Edition): well-formedness (§2.1), characters (§2.2), names (§2.3), comments (§2.5), processing
//! instructions (§2.6), CDATA (§2.7), the XML declaration (§2.8), end-of-line handling (§2.11),
//! character and predefined entity references (§4.1, §4.6) and attribute-value normalization
//! (§3.3.3).
//!
//! It builds a tree of elements, attributes and text, and refuses anything it can't read
//! exactly: no DTDs (so no entity expansion), more than one root, mismatched tags, undefined
//! entities. Input comes from cells, so depth and node counts are capped. Whitespace-only text is
//! dropped; comments and processing instructions are not kept as nodes.

/// Nodes (elements and text) one document may hold.
const MAX_NODES: usize = 100_000;
/// Elements one document may nest.
const MAX_DEPTH: usize = 256;

#[derive(Debug)]
pub(crate) enum Kind {
    Root,
    /// The qualified name as written (`ns:item`).
    Element {
        name: String,
    },
    Text(String),
}

#[derive(Debug)]
pub(crate) struct Node {
    pub kind: Kind,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub attrs: Vec<(String, String)>,
}

/// A parsed document. Nodes are stored in document order; node 0 is the root.
#[derive(Debug)]
pub(crate) struct Dom {
    pub nodes: Vec<Node>,
}

impl Dom {
    pub(crate) fn node(&self, i: usize) -> Option<&Node> {
        self.nodes.get(i)
    }
}

/// Parses `src` as one well-formed XML document; `None` when it isn't or is too big.
pub(crate) fn parse(src: &str) -> Option<Dom> {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    if !src.chars().all(is_xml_char) {
        return None;
    }
    // XML reads CRLF and a lone CR as one line feed, before any character reference is expanded.
    let normalized;
    let src = if src.contains('\r') {
        normalized = src.replace("\r\n", "\n").replace('\r', "\n");
        normalized.as_str()
    } else {
        src
    };
    let mut p = Parser {
        src,
        pos: 0,
        dom: Dom { nodes: vec![Node { kind: Kind::Root, parent: None, children: vec![], attrs: vec![] }] },
        open: vec![0],
        roots: 0,
        split: false,
    };
    p.document()?;
    Some(p.dom)
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    dom: Dom,
    /// Open elements, innermost last; the root node is always at the bottom.
    open: Vec<usize>,
    /// Root elements seen so far (one is allowed).
    roots: usize,
    /// A comment or processing instruction came after the last child, so text that follows it is a
    /// new text node, not a continuation of the one before.
    split: bool,
}

/// XML 1.0 `NameStartChar` (colon included).
pub(crate) fn is_name_start(c: char) -> bool {
    matches!(c,
        ':' | 'A'..='Z' | '_' | 'a'..='z' | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}' | '\u{2070}'..='\u{218F}'
        | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}' | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}'
        | '\u{10000}'..='\u{EFFFF}')
}

/// XML 1.0 `NameChar`: a start character, digits, `-`, `.`, the middle dot and combining marks.
pub(crate) fn is_name_char(c: char) -> bool {
    is_name_start(c) || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// Whether the body of an XML declaration (after `<?xml`) starts with a well-formed version:
/// white space, `version`, `=` (white space allowed around it) and `1.` with digits, quoted.
/// The encoding and standalone parts that may follow are not checked.
fn declares_version(body: &str) -> bool {
    const WS: [char; 4] = [' ', '\t', '\r', '\n'];
    let Some(rest) = body.strip_prefix(WS).map(|r| r.trim_start_matches(WS)) else { return false };
    let Some(rest) = rest.strip_prefix("version").map(|r| r.trim_start_matches(WS)) else { return false };
    let Some(rest) = rest.strip_prefix('=').map(|r| r.trim_start_matches(WS)) else { return false };
    let Some(quote) = rest.chars().next().filter(|&q| q == '"' || q == '\'') else { return false };
    let Some((num, after)) = rest.get(1..).and_then(|r| r.split_once(quote)) else { return false };
    let digits = num.strip_prefix("1.").unwrap_or("");
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) && (after.is_empty() || after.starts_with(WS))
}

/// XML 1.0 `Char`: what a document may contain at all, literally or as a character reference.
fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | ' '..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        self.src.get(self.pos..).unwrap_or("")
    }

    fn eat(&mut self, lit: &str) -> bool {
        if self.rest().starts_with(lit) {
            self.pos += lit.len();
            true
        } else {
            false
        }
    }

    fn skip_space(&mut self) {
        let rest = self.rest();
        self.pos += rest.len() - rest.trim_start_matches([' ', '\t', '\r', '\n']).len();
    }

    /// Consumes up to and including `end`, returning what came before it.
    fn until(&mut self, end: &str) -> Option<&'a str> {
        let rest = self.src.get(self.pos..)?;
        let at = rest.find(end)?;
        self.pos += at + end.len();
        rest.get(..at)
    }

    fn name(&mut self) -> Option<String> {
        let rest = self.rest();
        let mut chars = rest.char_indices();
        let (_, first) = chars.next()?;
        if !is_name_start(first) {
            return None;
        }
        let end = chars.find(|&(_, c)| !is_name_char(c)).map_or(rest.len(), |(i, _)| i);
        self.pos += end;
        rest.get(..end).map(str::to_string)
    }

    fn document(&mut self) -> Option<()> {
        // An XML declaration is only allowed first.
        if self.rest().starts_with("<?xml") && self.rest().get(5..).is_some_and(|r| r.starts_with([' ', '\t', '\r', '\n', '?'])) {
            self.pos += "<?xml".len();
            let body = self.until("?>")?;
            if !declares_version(body) {
                return None;
            }
        }
        loop {
            if self.pos >= self.src.len() {
                break;
            }
            if self.rest().starts_with('<') {
                self.markup()?;
            } else {
                self.text()?;
            }
        }
        (self.open.len() == 1 && self.roots == 1).then_some(())
    }

    fn markup(&mut self) -> Option<()> {
        if self.eat("<!--") {
            // A comment may not contain `--` or end in `-`.
            let body = self.until("-->")?;
            if body.contains("--") || body.ends_with('-') {
                return None;
            }
            self.split = true;
        } else if self.eat("<![CDATA[") {
            let data = self.until("]]>")?.to_string();
            self.add_text(&data, true)?;
        } else if self.eat("<?") {
            // A processing instruction names a target; `xml` is reserved for the declaration, which
            // is only allowed first.
            let body = self.until("?>")?;
            let target = body.split([' ', '\t', '\r', '\n']).next().unwrap_or("");
            let mut chars = target.chars();
            if !chars.next().is_some_and(is_name_start) || !chars.all(is_name_char) || target.eq_ignore_ascii_case("xml") {
                return None;
            }
            self.split = true;
        } else if self.rest().starts_with("<!") {
            // DOCTYPE (and with it, entity declarations) is not accepted.
            return None;
        } else if self.eat("</") {
            let name = self.name()?;
            self.skip_space();
            if !self.eat(">") {
                return None;
            }
            let top = self.open.pop().filter(|_| self.open.last().is_some())?;
            match &self.dom.node(top)?.kind {
                Kind::Element { name: open } if *open == name => {}
                _ => return None,
            }
        } else {
            self.eat("<");
            self.start_tag()?;
        }
        Some(())
    }

    fn start_tag(&mut self) -> Option<()> {
        let name = self.name()?;
        let mut attrs: Vec<(String, String)> = vec![];
        let self_closing = loop {
            let before = self.pos;
            self.skip_space();
            if self.eat("/>") {
                break true;
            }
            if self.eat(">") {
                break false;
            }
            // Attributes must be separated from the name and from each other.
            if self.pos == before {
                return None;
            }
            let key = self.name()?;
            self.skip_space();
            if !self.eat("=") {
                return None;
            }
            self.skip_space();
            let quote = if self.eat("\"") {
                "\""
            } else if self.eat("'") {
                "'"
            } else {
                return None;
            };
            let raw = self.until(quote)?.to_string();
            if raw.contains('<') || attrs.iter().any(|(k, _)| *k == key) {
                return None;
            }
            attrs.push((key, decode(&raw, true)?));
        };

        let parent = *self.open.last()?;
        if parent == 0 {
            self.roots += 1;
            if self.roots > 1 {
                return None;
            }
        }
        if self.open.len() > MAX_DEPTH || self.dom.nodes.len() >= MAX_NODES {
            return None;
        }
        let id = self.dom.nodes.len();
        self.dom.nodes.push(Node { kind: Kind::Element { name }, parent: Some(parent), children: vec![], attrs });
        self.dom.nodes.get_mut(parent)?.children.push(id);
        if !self_closing {
            self.open.push(id);
        }
        Some(())
    }

    fn text(&mut self) -> Option<()> {
        let rest = self.rest();
        let end = rest.find('<').unwrap_or(rest.len());
        let raw = rest.get(..end)?;
        // `]]>` may only end a CDATA section.
        if raw.contains("]]>") {
            return None;
        }
        self.pos += end;
        let decoded = decode(raw, false)?;
        self.add_text(&decoded, false)
    }

    fn add_text(&mut self, text: &str, cdata: bool) -> Option<()> {
        let parent = *self.open.last()?;
        if parent == 0 {
            // Outside the root element only whitespace is allowed.
            return text.trim_matches([' ', '\t', '\r', '\n']).is_empty().then_some(());
        }
        if !cdata && text.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
            return Some(());
        }
        if text.is_empty() {
            return Some(());
        }
        // Text and CDATA next to each other are one text node; a comment or processing instruction
        // between them keeps them apart.
        if !self.split
            && let Some(&last) = self.dom.node(parent)?.children.last()
            && let Some(Node { kind: Kind::Text(t), .. }) = self.dom.nodes.get_mut(last)
        {
            t.push_str(text);
            return Some(());
        }
        self.split = false;
        if self.dom.nodes.len() >= MAX_NODES {
            return None;
        }
        let id = self.dom.nodes.len();
        self.dom.nodes.push(Node { kind: Kind::Text(text.to_string()), parent: Some(parent), children: vec![], attrs: vec![] });
        self.dom.nodes.get_mut(parent)?.children.push(id);
        Some(())
    }
}

/// Replaces the five predefined entities and numeric character references; `None` for any other
/// reference or a stray `&`. In attribute values, literal tabs and line breaks become spaces, but
/// ones written as character references (`&#9;`) are kept.
fn decode(raw: &str, attribute: bool) -> Option<String> {
    let literal = |s: &str| if attribute { s.replace(['\t', '\n', '\r'], " ") } else { s.to_string() };
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        out.push_str(&literal(rest.get(..at)?));
        let after = rest.get(at + 1..)?;
        let semi = after.find(';')?;
        let entity = after.get(..semi)?;
        match entity {
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "amp" => out.push('&'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => {
                let digits = entity.strip_prefix('#')?;
                let code = match digits.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => digits.parse::<u32>().ok()?,
                };
                let c = char::from_u32(code).filter(|&c| is_xml_char(c))?;
                out.push(c);
            }
        }
        rest = after.get(semi + 1..)?;
    }
    out.push_str(&literal(rest));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(dom: &Dom) -> String {
        dom.nodes
            .iter()
            .filter_map(|n| match &n.kind {
                Kind::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn reads_elements_attributes_and_text() {
        let dom = parse("<?xml version='1.0'?><!-- c --><r a='1' b=\"x &amp; y\"><p>one</p><p>two</p></r>").unwrap();
        assert_eq!(text_of(&dom), "onetwo");
        let root = dom.node(1).unwrap();
        assert_eq!(root.attrs, vec![("a".to_string(), "1".to_string()), ("b".to_string(), "x & y".to_string())]);
        assert_eq!(root.children.len(), 2);
    }

    #[test]
    fn decodes_entities_and_cdata() {
        assert_eq!(text_of(&parse("<a>&lt;&#65;&#x42;&gt;</a>").unwrap()), "<AB>");
        assert_eq!(text_of(&parse("<a>x<![CDATA[<&>]]>y</a>").unwrap()), "x<&>y");
    }

    #[test]
    fn drops_whitespace_between_elements() {
        let dom = parse("<a>\n  <b>x</b>\n  <c/>\n</a>").unwrap();
        assert_eq!(dom.node(1).unwrap().children.len(), 2);
        assert_eq!(text_of(&dom), "x");
    }

    #[test]
    fn rejects_what_is_not_well_formed() {
        for bad in [
            "",
            "text",
            "<a>",
            "<a></b>",
            "<a><b></a></b>",
            "<a/><b/>",
            "<a/>tail",
            "<a>&nope;</a>",
            "<a>&amp</a>",
            "<a b=1/>",
            "<a b='1' b='2'/>",
            "<a b='<'/>",
            "<a b='1'c='2'/>",
            "</a>",
            "<1a/>",
            "<!DOCTYPE a [<!ENTITY e 'x'>]><a>&e;</a>",
            "<a>&#0;</a>",
            "<a>&#xD800;</a>",
            // A comment holding `--` or ending in `-`.
            "<a>x<!--a--b--></a>",
            "<a>x<!-- a ---></a>",
            // An XML declaration without a version, or anywhere but first; a target-less instruction.
            "<?xml?><a/>",
            "<?xml version?><a/>",
            "<?xml version=1.0?><a/>",
            "<?xml versionfoo?><a/>",
            "<?xml version='1.0\"?><a/>",
            "<?xml version='2.0'?><a/>",
            "<?xml version='1.0'encoding='UTF-8'?><a/>",
            "<a>x<?xml version='1.0'?></a>",
            "<a><? x?></a>",
            // `]]>` outside CDATA.
            "<r><v>a]]>b</v></r>",
            // Characters XML excludes, literal or referenced.
            "<a>&#xFFFE;</a>",
            "<a>\u{FFFF}</a>",
            "<a><![CDATA[\u{FFFE}]]></a>",
            "<a b='\u{FFFE}'/>",
        ] {
            assert!(parse(bad).is_none(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn accepts_comments_instructions_and_combining_marks_where_xml_allows() {
        for ok in [
            "<a><!-- - a - --><?pi some data?><?x?>x</a>",
            "<?xml version='1.0'?><a/>",
            "<?xml version = \"1.10\" encoding='UTF-8'?><a/>",
            "<e\u{301}>x</e\u{301}>",
            "<a>]]</a>",
            "<a>\u{10000}</a>",
        ] {
            assert!(parse(ok).is_some(), "{ok:?} should parse");
        }
    }

    #[test]
    fn caps_depth_and_size() {
        let deep = format!("{}{}", "<a>".repeat(300), "</a>".repeat(300));
        assert!(parse(&deep).is_none());
        let wide = format!("<r>{}</r>", "<a/>".repeat(MAX_NODES));
        assert!(parse(&wide).is_none());
        assert!(parse(&format!("<r>{}</r>", "<a/>".repeat(1000))).is_some());
    }

    #[test]
    fn handles_multibyte_text_without_slicing_inside_a_char() {
        assert_eq!(text_of(&parse("<é>日本語 &amp; ✓</é>").unwrap()), "日本語 & ✓");
    }
    #[test]
    fn attribute_whitespace_follows_the_xml_rules() {
        let attr = |src: &str| {
            let dom = parse(src).unwrap();
            dom.nodes.iter().find_map(|n| n.attrs.first().map(|(_, v)| v.clone())).unwrap()
        };
        // Literal tabs and line breaks become one space each; a CRLF is one line break.
        assert_eq!(attr("<a b='x\ty\nz\r\nw'/>"), "x y z w");
        // The same characters written as references are kept.
        assert_eq!(attr("<a b='x&#9;y&#10;z&#13;w'/>"), "x\ty\nz\rw");
    }

    #[test]
    fn text_line_endings_are_normalized_but_references_are_kept() {
        let dom = parse("<a>x\r\ny\rz&#13;w</a>").unwrap();
        assert_eq!(text_of(&dom), "x\ny\nz\rw");
    }
}
