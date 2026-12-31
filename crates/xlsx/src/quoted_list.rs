//! Literal list sources with quoted items. A validation list whose items hold commas is kept as
//! `""a,b",c"`: the text of its `x12ac:list` (`"a,b",c`) inside the quotes of a literal.

/// A list source with quoted items: its text without the outer quotes, and its items.
pub struct QuotedList<'a> {
    pub text: &'a str,
    pub items: Vec<String>,
}

impl<'a> QuotedList<'a> {
    /// `None` for any other source, such as a plain literal (`"a,b"`, inner quotes doubled).
    pub fn parse(source: &'a str) -> Option<QuotedList<'a>> {
        let text = source.trim().strip_prefix('"')?.strip_suffix('"')?;
        if quotes_are_doubled(text) {
            return None;
        }
        let (items, true) = split_items(text)? else { return None };
        Some(QuotedList { text, items })
    }

    /// The plain literal with the same text, for readers without quoted items.
    pub fn plain_source(&self) -> String {
        plain_source(&self.items.join(","))
    }
}

/// The model's source for the text of an `x12ac:list`, `None` when its quotes are malformed.
pub fn source_of(text: &str) -> Option<String> {
    let source = format!("\"{text}\"");
    if QuotedList::parse(&source).is_some() {
        return Some(source);
    }
    split_items(text).map(|(items, _)| plain_source(&items.join(",")))
}

fn plain_source(items: &str) -> String {
    format!("\"{}\"", items.replace('"', "\"\""))
}

fn quotes_are_doubled(text: &str) -> bool {
    !text.replace("\"\"", "").contains('"')
}

/// The items of `"a,b",c` and whether any is quoted, or `None` when a quote has no partner.
fn split_items(text: &str) -> Option<(Vec<String>, bool)> {
    let mut items = Vec::new();
    let mut any_quoted = false;
    let mut rest = Some(text);
    while let Some(item) = rest {
        let (value, after) = match item.strip_prefix('"') {
            Some(quoted) => {
                any_quoted = true;
                split_quoted_item(quoted)?
            }
            None => split_plain_item(item)?,
        };
        items.push(value);
        rest = after;
    }
    Some((items, any_quoted))
}

fn split_plain_item(item: &str) -> Option<(String, Option<&str>)> {
    let (value, after) = item.split_once(',').map_or((item, None), |(value, after)| (value, Some(after)));
    (value.matches('"').count() % 2 == 0).then(|| (value.replace("\"\"", "\""), after))
}

/// Splits `a,b",c`, the text after an opening quote, into the item and what follows its comma.
fn split_quoted_item(text: &str) -> Option<(String, Option<&str>)> {
    let mut value = String::new();
    let mut rest = text;
    loop {
        let (part, after) = rest.split_once('"')?;
        value.push_str(part);
        if let Some(more) = after.strip_prefix('"') {
            value.push('"');
            rest = more;
        } else if after.is_empty() {
            return Some((value, None));
        } else {
            return Some((value, Some(after.strip_prefix(',')?)));
        }
    }
}
