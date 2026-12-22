//! The `.osts` file: Office Scripts' own JSON format (version 0.3.0), as Excel's Automate
//! editor stores it in OneDrive/SharePoint. GridCraft reads and writes it for transfer, and its
//! own store keeps each script in the same shape (plus a `gridcraft` field with its record
//! metadata), so a file taken from the store can be handed to Excel and one taken from Excel
//! can be kept.
//!
//! Nothing here runs code. The body is text; it is checked by [`crate::syntax`] and must define
//! `main`. Unknown top-level fields are kept and written back, so a file from a newer Excel
//! survives a round trip through GridCraft.

use serde_json::{Map, Value as Json, json};

use crate::{MAX_NAME_CHARS, syntax};

/// The format version GridCraft writes.
pub const FORMAT_VERSION: &str = "0.3.0";
/// Largest `.osts` accepted, in bytes. The code is capped at 100,000 characters; metadata and
/// unknown fields get room, and nothing larger is a script Excel would write.
pub const MAX_OSTS_BYTES: usize = 2 * 1024 * 1024;
/// The default `parameterInfo` for a script with no parameters, as a JSON string (the field is a
/// string holding JSON, not a nested object).
pub const DEFAULT_PARAMETER_INFO: &str =
    "{\"version\":1,\"originalParameterOrder\":[],\"parameterSchema\":{},\"returnSchema\":{},\"signature\":{\"comment\":\"\",\"parameters\":[]}}";
/// The `apiInfo` GridCraft honours: the synchronous ExcelScript API.
pub const SYNCHRONOUS_API_INFO: &str = "{\"variant\":\"synchronous\",\"variantVersion\":2}";

/// Why an `.osts` file could not be read.
#[derive(Debug, thiserror::Error)]
pub enum OstsError {
    #[error("the script file is too large: {0} bytes (at most {MAX_OSTS_BYTES})")]
    TooLarge(usize),
    #[error("the script file is not Office Scripts JSON: {0}")]
    Json(String),
    #[error("{0}")]
    Name(String),
    #[error("the script file has no `{0}` field")]
    Missing(&'static str),
    #[error("the script file is version {0}; GridCraft reads 0.x Office Scripts files")]
    Version(String),
    #[error("the script has no `main` function")]
    NoMain,
    #[error("{0}")]
    Syntax(#[from] crate::SyntaxError),
}

/// The Office Scripts JSON fields, with every unknown top-level field kept in [`OstsFile::extra`].
#[derive(Clone, Debug, PartialEq)]
pub struct OstsFile {
    pub version: String,
    /// The body exactly as the file holds it (CRLF line endings, as Excel writes them).
    pub body: String,
    pub description: String,
    pub no_code_metadata: String,
    /// A JSON string, not a nested object.
    pub parameter_info: String,
    /// A JSON string, not a nested object.
    pub api_info: String,
    /// Fields this crate does not know, written back unchanged.
    pub extra: Map<String, Json>,
}

impl Default for OstsFile {
    fn default() -> Self {
        OstsFile {
            version: FORMAT_VERSION.into(),
            body: String::new(),
            description: String::new(),
            no_code_metadata: String::new(),
            parameter_info: DEFAULT_PARAMETER_INFO.into(),
            api_info: SYNCHRONOUS_API_INFO.into(),
            extra: Map::new(),
        }
    }
}

impl OstsFile {
    /// A file for a script whose body is `code` (line endings become CRLF, as Office writes).
    pub fn for_script(name: &str, code: &str) -> OstsFile {
        OstsFile { body: to_crlf(code), description: name.to_string(), ..OstsFile::default() }
    }

    /// Parses a whole `.osts` file. `gridcraft` (this crate's own record metadata in its store)
    /// is left in [`OstsFile::extra`], so a store file can carry it and an exported file does not.
    pub fn parse(text: &str) -> Result<OstsFile, OstsError> {
        if text.len() > MAX_OSTS_BYTES {
            return Err(OstsError::TooLarge(text.len()));
        }
        let value: Json = serde_json::from_str(text).map_err(|e| OstsError::Json(e.to_string()))?;
        let Json::Object(mut object) = value else { return Err(OstsError::Json("the top level is not an object".into())) };
        let version = string_field(&mut object, "version")?.ok_or(OstsError::Missing("version"))?;
        if !version.starts_with("0.") {
            return Err(OstsError::Version(version));
        }
        let body = string_field(&mut object, "body")?.ok_or(OstsError::Missing("body"))?;
        // A body over the character limit is reported by `syntax::check` below with the limit,
        // not as a byte size: a 150,000-character body is far below the 2 MiB file bound.
        // Excel's editor always writes a main function; a file without one is not a script.
        if !has_main(&body) {
            return Err(OstsError::NoMain);
        }
        // The character limit applies to the editor's LF text; the file carries CRLF and
        // `code()` normalizes it, so count the normalized form.
        syntax::check(&body.replace("\r\n", "\n"))?;
        Ok(OstsFile {
            version,
            body,
            description: string_field(&mut object, "description")?.unwrap_or_default(),
            no_code_metadata: string_field(&mut object, "noCodeMetadata")?.unwrap_or_default(),
            parameter_info: string_field(&mut object, "parameterInfo")?.unwrap_or_else(|| DEFAULT_PARAMETER_INFO.into()),
            api_info: string_field(&mut object, "apiInfo")?.unwrap_or_else(|| SYNCHRONOUS_API_INFO.into()),
            extra: object,
        })
    }

    /// The file as JSON (pretty, one object). Known fields are written in Office's order; the
    /// unknown ones follow unchanged.
    pub fn to_json(&self) -> String {
        let mut object = Map::new();
        object.insert("version".into(), Json::String(self.version.clone()));
        object.insert("body".into(), Json::String(self.body.clone()));
        object.insert("description".into(), Json::String(self.description.clone()));
        object.insert("noCodeMetadata".into(), Json::String(self.no_code_metadata.clone()));
        object.insert("parameterInfo".into(), Json::String(self.parameter_info.clone()));
        object.insert("apiInfo".into(), Json::String(self.api_info.clone()));
        for (key, value) in &self.extra {
            object.insert(key.clone(), value.clone());
        }
        serde_json::to_string_pretty(&Json::Object(object)).unwrap_or_else(|_| "{}".into())
    }

    /// The body as Rust/editor text: LF line endings.
    pub fn code(&self) -> String {
        self.body.replace("\r\n", "\n").replace('\r', "\n")
    }

    /// Replaces the body from editor text, keeping CRLF as the file format requires.
    pub fn set_code(&mut self, code: &str) {
        self.body = to_crlf(code);
    }

    /// The parsed `apiInfo` and whether GridCraft can honour it. Only the synchronous variant
    /// exists in the public API; a future asynchronous one is reported, not guessed at.
    pub fn api(&self) -> (Option<Json>, bool) {
        let parsed = serde_json::from_str::<Json>(&self.api_info).ok();
        let honoured =
            parsed.as_ref().and_then(|v| v.get("variant")).and_then(Json::as_str).is_none_or(|variant| variant.eq_ignore_ascii_case("synchronous"));
        (parsed, honoured)
    }

    /// Takes `gridcraft` (the record metadata) out, for a file exported to Excel.
    pub fn without_record(&self) -> OstsFile {
        let mut out = self.clone();
        out.extra.remove("gridcraft");
        out
    }

    /// The GridCraft record metadata stored in a file, when it has it.
    pub fn record_meta(&self) -> Option<RecordMeta> {
        let meta = self.extra.get("gridcraft")?.as_object()?;
        let id = meta.get("id").and_then(Json::as_str)?.to_string();
        let name = meta.get("name").and_then(Json::as_str)?.to_string();
        let created = meta.get("created").and_then(Json::as_u64).unwrap_or(0);
        let modified = meta.get("modified").and_then(Json::as_u64).unwrap_or(created);
        Some(RecordMeta { id, name, created, modified })
    }

    /// Sets the `gridcraft` metadata field (a store file carries it; an exported file drops it).
    pub fn set_record_meta(&mut self, meta: &RecordMeta) {
        self.extra.insert("gridcraft".into(), json!({"id": meta.id, "name": meta.name, "created": meta.created, "modified": meta.modified}));
    }
}

/// Everything in an `.osts` file except the body: kept with a stored script so an export writes
/// the fields it arrived with (including unknown ones), while the body follows the editor.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OstsMeta {
    pub version: String,
    pub description: String,
    pub no_code_metadata: String,
    pub parameter_info: String,
    pub api_info: String,
    pub extra: Map<String, Json>,
}

impl Default for OstsMeta {
    fn default() -> Self {
        let file = OstsFile::default();
        OstsMeta {
            version: file.version,
            description: file.description,
            no_code_metadata: file.no_code_metadata,
            parameter_info: file.parameter_info,
            api_info: file.api_info,
            extra: Map::new(),
        }
    }
}

impl OstsMeta {
    /// The metadata of a parsed file.
    pub fn from_file(file: &OstsFile) -> OstsMeta {
        OstsMeta {
            version: file.version.clone(),
            description: file.description.clone(),
            no_code_metadata: file.no_code_metadata.clone(),
            parameter_info: file.parameter_info.clone(),
            api_info: file.api_info.clone(),
            extra: file.extra.iter().filter(|(k, _)| k.as_str() != "gridcraft").map(|(k, v)| (k.clone(), v.clone())).collect(),
        }
    }

    /// The file for `code` with these fields (a fresh default file when there are none).
    pub fn file(&self, code: &str) -> OstsFile {
        OstsFile {
            version: if self.version.is_empty() { FORMAT_VERSION.into() } else { self.version.clone() },
            body: to_crlf(code),
            description: self.description.clone(),
            no_code_metadata: self.no_code_metadata.clone(),
            parameter_info: if self.parameter_info.is_empty() { DEFAULT_PARAMETER_INFO.into() } else { self.parameter_info.clone() },
            api_info: if self.api_info.is_empty() { SYNCHRONOUS_API_INFO.into() } else { self.api_info.clone() },
            extra: self.extra.clone(),
        }
    }
}

/// The record fields GridCraft keeps beside an `.osts` body in its own store.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordMeta {
    pub id: String,
    pub name: String,
    pub created: u64,
    pub modified: u64,
}

/// CRLF line endings, as Office writes them.
pub fn to_crlf(code: &str) -> String {
    let mut out = String::with_capacity(code.len().saturating_add(code.len() / 20));
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\r\n");
            }
            '\n' => out.push_str("\r\n"),
            other => out.push(other),
        }
    }
    out
}

fn string_field(object: &mut Map<String, Json>, key: &str) -> Result<Option<String>, OstsError> {
    match object.remove(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(s)) => Ok(Some(s)),
        Some(_) => Err(OstsError::Json(format!("`{key}` is not text"))),
    }
}

/// Whether the body defines `main`, allowing whitespace and comments between the words.
fn has_main(body: &str) -> bool {
    let mut compact = String::with_capacity(body.len());
    let mut chars = body.chars().peekable();
    let mut previous: Option<char> = None;
    let mut before_previous: Option<char> = None;
    let mut word = String::new();
    let mut word_property = false;
    let mut gap = false;
    let mut paren_depth = 0usize;
    let mut for_paren: Option<usize> = None;
    let mut for_pending = false;
    let mut for_semis = 0usize;
    let mut for_brace = 0usize;
    let mut for_bracket = 0usize;
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut after_regex = false;
    let mut word_after_equals = false;
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                        break;
                    }
                }
                gap = true;
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                for c in chars.by_ref() {
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
                gap = true;
            }
            // A regex literal is not a string: keep it whole so a quote inside it does not hide
            // the function after it.
            '/' if regex_starts(
                previous,
                before_previous,
                &word,
                word_property,
                word == "of" && for_paren.is_some() && !word_after_equals && for_semis == 0,
            ) || (previous == Some('/') && !after_regex) =>
            {
                compact.push('/');
                let mut class = false;
                while let Some(n) = chars.next() {
                    match n {
                        '\\' => {
                            chars.next();
                        }
                        '[' => class = true,
                        ']' => class = false,
                        '/' if !class => break,
                        '\n' => break,
                        _ => {}
                    }
                }
                compact.pop();
                compact.push(' ');
                before_previous = previous;
                previous = Some('/');
                word.clear();
                word_property = false;
                gap = false;
                after_regex = true;
            }
            // A comment marker inside a literal is text, not a comment: keep the literal whole.
            quote @ ('"' | '\'' | '`') => {
                // Literal contents are not code: do not let a string's text look like `main`.
                compact.push(' ');
                skip_literal(&mut chars, quote);
                before_previous = previous;
                previous = Some(quote);
                word.clear();
                word_property = false;
                gap = false;
            }
            c if c.is_whitespace() => gap = true,
            c => {
                after_regex = false;
                compact.push(c);
                match c {
                    '{' => brace_depth += 1,
                    '}' => brace_depth = brace_depth.saturating_sub(1),
                    '[' => bracket_depth += 1,
                    ']' => bracket_depth = bracket_depth.saturating_sub(1),
                    _ => {}
                }
                if c == '(' {
                    if word == "for" || for_pending {
                        for_paren = Some(paren_depth);
                    }
                    for_pending = false;
                    word.clear();
                    if for_paren == Some(paren_depth) {
                        for_semis = 0;
                        for_brace = brace_depth;
                        for_bracket = bracket_depth;
                    }
                    paren_depth += 1;
                } else if c == ';' && for_paren.is_some_and(|p| paren_depth == p + 1) && brace_depth == for_brace && bracket_depth == for_bracket {
                    for_semis += 1;
                } else if c == ')' {
                    if for_paren == Some(paren_depth.saturating_sub(1)) {
                        for_paren = None;
                    }
                    paren_depth = paren_depth.saturating_sub(1);
                }
                if c.is_alphanumeric() || c == '_' || c == '$' {
                    if gap || word.is_empty() {
                        if word == "for" {
                            for_pending = true;
                        }
                        word.clear();
                        word_after_equals = previous == Some('=');
                        word_property = previous == Some('.');
                        gap = false;
                    }
                    word.push(c);
                } else {
                    // A postfix `!` follows a value; keep the word so a keyword before it
                    // (`return !/…/`) still classifies the slash.
                    if c != '!' {
                        if word == "for" {
                            for_pending = true;
                        }
                        word.clear();
                        word_property = false;
                    }
                    gap = false;
                }
                before_previous = previous;
                previous = Some(c);
            }
        }
    }
    let mut depth_at = vec![0i32; compact.len() + 1];
    let mut depth = 0i32;
    for (i, c) in compact.bytes().enumerate() {
        match c {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        depth_at[i + 1] = depth;
    }
    let top_level = |i: usize| depth_at.get(i).copied().unwrap_or(depth) == 0;
    let token = |needle: &str, allow_digit: bool| {
        compact.match_indices(needle).any(|(i, _)| {
            top_level(i)
                && ((compact[..i].ends_with("async")
                    && compact[..i]
                        .trim_end_matches("async")
                        .chars()
                        .next_back()
                        .is_none_or(|c| (allow_digit && c.is_ascii_digit()) || !(c.is_alphanumeric() || matches!(c, '_' | '$'))))
                    || compact[..i]
                        .chars()
                        .next_back()
                        .is_none_or(|c| (allow_digit && c.is_ascii_digit()) || !(c.is_alphanumeric() || matches!(c, '_' | '$' | '.'))))
        })
    };
    token("functionmain(", true) || token("main=(", false) || token("main=function", false)
}

/// Skips one quoted literal, following template interpolations (including nested literals and
/// templates) so a quote inside `${…}` cannot end the outer template.
fn skip_literal(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, quote: char) {
    while let Some(c) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if quote == '`' && c == '$' && chars.peek() == Some(&'{') {
            chars.next();
            let mut depth = 1usize;
            let mut prev = '{';
            while depth > 0 {
                let Some(c) = chars.next() else { return };
                match c {
                    '/' if chars.peek() == Some(&'/') => {
                        for n in chars.by_ref() {
                            if matches!(n, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                                break;
                            }
                        }
                        prev = ';';
                    }
                    '/' if chars.peek() == Some(&'*') => {
                        chars.next();
                        let mut p = '\0';
                        for n in chars.by_ref() {
                            if p == '*' && n == '/' {
                                break;
                            }
                            p = n;
                        }
                        prev = ';';
                    }
                    '/' if matches!(prev, '{' | '(' | ',' | '=' | ':' | '[') => {
                        let mut class = false;
                        while let Some(n) = chars.next() {
                            match n {
                                '\\' => {
                                    chars.next();
                                }
                                '[' => class = true,
                                ']' => class = false,
                                '/' if !class => break,
                                _ => {}
                            }
                        }
                        prev = ';';
                    }
                    '{' => {
                        depth += 1;
                        prev = c;
                    }
                    '}' => {
                        depth -= 1;
                        prev = c;
                    }
                    q @ ('"' | '\'' | '`') => {
                        skip_literal(chars, q);
                        prev = ';';
                    }
                    _ if c.is_whitespace() => {}
                    _ => prev = c,
                }
            }
        } else if c == quote {
            return;
        }
    }
}

/// Whether a `/` after this token starts a regex literal (the places JavaScript allows an
/// expression), used only to keep literals whole while looking for `main`.
fn regex_starts(previous: Option<char>, before_previous: Option<char>, word: &str, word_property: bool, of_in_for: bool) -> bool {
    if word_property || (matches!(previous, Some('+' | '-')) && before_previous == previous) {
        return false;
    }
    // A postfix non-null assertion ends an expression: `value! / 2` divides.
    if previous == Some('!')
        && before_previous.is_some_and(|c| c.is_alphanumeric() || ")]}`\"'".contains(c))
        && !matches!(word, "return" | "typeof" | "case" | "delete" | "void" | "in" | "of" | "new" | "throw")
    {
        return false;
    }
    match previous {
        None => true,
        Some(c) => {
            "([{=,:;!&|?+-*%<>~^".contains(c)
                || matches!(
                    word,
                    "return" | "typeof" | "case" | "delete" | "void" | "in" | "new" | "throw" | "else" | "do" | "instanceof" | "yield" | "await"
                )
                || (word == "of" && of_in_for)
        }
    }
}

/// Validates a user-visible name (the description) for a file; empty falls back to the file stem.
pub fn check_description(name: &str) -> Result<String, OstsError> {
    let trimmed = name.trim();
    if trimmed.chars().count() > MAX_NAME_CHARS {
        return Err(OstsError::Name(format!("a script name can be at most {MAX_NAME_CHARS} characters")));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(OstsError::Name("a script name can't hold control characters".into()));
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_description_is_a_name_error_not_a_json_error() {
        let long = "x".repeat(MAX_NAME_CHARS + 1);
        assert!(matches!(check_description(&long), Err(OstsError::Name(_))));
    }

    const BODY: &str = "function main(workbook: ExcelScript.Workbook) {\r\n  workbook.getActiveWorksheet().getRange(\"A1\").setValue(1);\r\n}\r\n";

    fn file(extra: Json) -> String {
        let mut object = serde_json::Map::new();
        object.insert("version".into(), json!("0.3.0"));
        object.insert("body".into(), json!(BODY));
        object.insert("description".into(), json!("Test"));
        object.insert("noCodeMetadata".into(), json!(""));
        object.insert("parameterInfo".into(), json!(DEFAULT_PARAMETER_INFO));
        object.insert("apiInfo".into(), json!(SYNCHRONOUS_API_INFO));
        if let Json::Object(more) = extra {
            for (k, v) in more {
                object.insert(k, v);
            }
        }
        serde_json::to_string(&Json::Object(object)).unwrap()
    }

    #[test]
    fn a_file_round_trips_with_crlf_and_unknown_fields() {
        let text = file(json!({"futureField": {"nested": [1, 2]}}));
        let parsed = OstsFile::parse(&text).unwrap();
        assert_eq!(parsed.code(), BODY.replace("\r\n", "\n"));
        let out = parsed.to_json();
        let again = OstsFile::parse(&out).unwrap();
        assert_eq!(again, parsed);
        assert!(out.contains("futureField"));
        assert!(out.contains("\\r\\n"));
    }

    #[test]
    fn the_record_metadata_is_kept_in_the_store_and_stripped_on_export() {
        let mut parsed = OstsFile::parse(&file(json!({}))).unwrap();
        parsed.set_record_meta(&RecordMeta { id: "a".into(), name: "A".into(), created: 1, modified: 2 });
        let stored = parsed.to_json();
        let again = OstsFile::parse(&stored).unwrap();
        assert_eq!(again.record_meta().unwrap().id, "a");
        let exported = again.without_record();
        assert!(exported.record_meta().is_none());
        assert!(!exported.to_json().contains("gridcraft"));
    }

    #[test]
    fn edits_replace_the_body_with_crlf() {
        let mut parsed = OstsFile::parse(&file(json!({}))).unwrap();
        parsed.set_code("function main() {\n  console.log(1);\n}\n");
        assert!(parsed.body.contains("\r\n"));
        assert!(!parsed.code().contains('\r'));
    }

    #[test]
    fn a_comment_marker_inside_a_literal_does_not_hide_main() {
        let body = "const marker = \"/*\";\nfunction main() {}\n";
        assert!(has_main(body), "the literal's comment marker must not consume the function");
    }

    #[test]
    fn main_must_be_a_top_level_binding() {
        assert!(!has_main("const obj = { main: () => 1 };"));
        assert!(!has_main("const helper = () => { function main() {} };"));
        assert!(has_main("async function main(workbook) {}"));
        assert!(has_main("const x = 1\nasync function main() {}"));
        assert!(has_main("const x = 1\nfunction main() {}"));
        assert!(!has_main("const sub1main = function () {};"));
        assert!(!has_main("const myasyncmain = () => {};"));
        assert!(has_main("const marker = \"\\{\"; function main() {}"));
    }

    #[test]
    fn for_await_headers_recognize_of() {
        assert!(has_main("async function helper() { for await (const s of /\"/.exec('x') || []) {} } function main() {}"));
    }

    #[test]
    fn regex_contents_and_property_context_do_not_hide_or_invent_main() {
        assert!(!has_main("const r = /functionmain()/;"));
        assert!(has_main("const obj = {return: 4}; const n = obj.return! / 2; function main() {}"));
    }

    #[test]
    fn for_of_regex_and_identifier_of_are_distinguished() {
        assert!(has_main("function main(){ for (const s of /\"/.exec('x') || []) {} }"));
        assert!(has_main("const of = 4; const n = of / 2; function main() {}"));
        assert!(has_main("const of = 4; for (let i = of / 2; i < 3; i++) {} function main() {}"));
        assert!(has_main("const obj = {const: 1}; obj.const; for (const s of /\"/.exec('x') || []) {} function main() {}"));
        assert!(has_main("const of = 4; for (let i = 0; i < of / 2; i++) {} function main() {}"));
        assert!(has_main("for (const [x = function() { return 1; }] of []) {} function main() {}"));
        assert!(has_main("function helper(){const of=4; for(let i=0; i<3; i++){} } function main() {}"));
    }

    #[test]
    fn adjacent_slashes_distinguish_division_from_a_regex_terminator() {
        assert!(has_main("const n = 1 / /\"/.test(\"x\"); function main() {}"));
        assert!(has_main("const n = /x/ / 2; function main() {}"));
        assert!(has_main("const n = /a/ / /\"/.test('x'); function main() {}"));
    }

    #[test]
    fn template_interpolations_do_not_hide_main() {
        assert!(has_main("const marker = `outer ${`\"`}`; function main() {}"));
        assert!(has_main("const marker = `outer ${/* { */ 1}`; function main() {}"));
        assert!(has_main("const marker = `outer ${/\\{/.source}`; function main() {}"));
        assert!(has_main("const marker = `outer ${ /[/*]/.source}`; function main() {}"));
        assert!(has_main("const marker = `outer ${// note\r1}`; function main() {}"));
    }

    #[test]
    fn line_and_word_boundaries_keep_main_detection_honest() {
        assert!(has_main("// note\u{2028}function main(workbook) {}"));
        assert!(!has_main("const domain = () => { return 1; };"));
        assert!(has_main("const value = 4; const n = value! / 2; function main() {}"));
        assert!(has_main("const test = () => { return !/\"/.test('x'); }; function main() {}"));
    }

    #[test]
    fn a_postfix_non_null_assertion_does_not_hide_main() {
        assert!(has_main("const value = 4; const n = value! / 2; function main() {}"));
    }

    #[test]
    fn a_literal_that_contains_main_is_not_an_entry_point() {
        assert!(!has_main("const label = \"functionmain(\";"));
    }

    #[test]
    fn a_regex_literal_does_not_hide_main() {
        let body = "const pattern = /\"/;\nfunction main() {}\n";
        assert!(has_main(body), "a quote inside a regex literal must not swallow the function");
    }

    #[test]
    fn division_after_a_property_or_postfix_is_not_a_regex() {
        assert!(has_main("const obj={of:4}; const n=obj.of / 2; function main(){}"));
        assert!(has_main("let i=4; const n=i++ / 2; function main(){}"));
    }

    #[test]
    fn malformed_inputs_are_structured_errors() {
        assert!(matches!(OstsFile::parse("not json"), Err(OstsError::Json(_))));
        assert!(matches!(OstsFile::parse("[]"), Err(OstsError::Json(_))));
        assert!(matches!(OstsFile::parse("{\"version\":\"0.3.0\"}"), Err(OstsError::Missing("body"))));
        assert!(matches!(OstsFile::parse(&file(json!({"version": "1.0"}))), Err(OstsError::Version(_))));
        let no_main = file(json!({"body": "const x = 1;"}));
        assert!(matches!(OstsFile::parse(&no_main), Err(OstsError::NoMain)));
        let broken = file(json!({"body": "function main() {"}));
        assert!(matches!(OstsFile::parse(&broken), Err(OstsError::Syntax(_))));
    }

    #[test]
    fn the_api_variant_is_reported() {
        let parsed = OstsFile::parse(&file(json!({}))).unwrap();
        assert!(parsed.api().1);
        let async_file = file(json!({"apiInfo": "{\"variant\":\"asynchronous\"}"}));
        assert!(!OstsFile::parse(&async_file).unwrap().api().1);
    }

    #[test]
    fn oversized_files_are_refused_before_parsing() {
        let huge = "x".repeat(MAX_OSTS_BYTES + 1);
        assert!(matches!(OstsFile::parse(&huge), Err(OstsError::TooLarge(_))));
    }

    #[test]
    fn a_body_over_the_character_limit_names_the_limit() {
        // A body of 100,001 characters is far below the 2 MiB file bound: the error names the
        // character limit instead of reporting a contradictory byte size.
        let body = format!("function main() {{ /* {} */ }}", "x".repeat(crate::MAX_CODE_CHARS));
        let text = file(json!({"body": body}));
        let error = OstsFile::parse(&text).unwrap_err().to_string();
        assert!(error.contains(&crate::MAX_CODE_CHARS.to_string()), "{error}");
        assert!(!error.contains("at most 2097152"), "{error}");
    }

    #[test]
    fn crlf_conversion_never_doubles() {
        assert_eq!(to_crlf("a\nb\r\nc\rd"), "a\r\nb\r\nc\r\nd");
    }
}
