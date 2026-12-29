//! Cache field names for a PivotTable saved before a refresh.
//!
//! One rule decides them. Headers are compared as the refresh reads them (the caller's
//! [`CellText`](crate::CellText), ignoring case), and always the header itself, never a number
//! added here to tell equal headers apart. A column keeps the cached name of its own header, or,
//! when its header is new, the cached name at its position. Only columns left without a cached
//! name get a new one, numbered as a refresh numbers repeated headers.

use std::collections::{HashMap, HashSet};

/// The header text of each column, with a name by position for a blank one.
fn header_names(headers: &[String]) -> Vec<String> {
    headers.iter().enumerate().map(|(k, h)| if h.trim().is_empty() { format!("Column{}", k + 1) } else { h.clone() }).collect()
}

/// `names` made unique as a refresh does: a repeated one gets a number.
fn number_repeats(names: &[String]) -> Vec<String> {
    let mut taken = HashSet::new();
    let mut next = HashMap::new();
    names.iter().map(|h| numbered(h, &mut next, &mut taken, &HashSet::new())).collect()
}

/// `header`, or its first numbered copy that is neither taken nor in `avoid`. `next` holds the
/// number to try next for each header, so thousands of equal headers take linear time.
fn numbered(header: &str, next: &mut HashMap<String, usize>, taken: &mut HashSet<String>, avoid: &HashSet<String>) -> String {
    let key = header.to_lowercase();
    if taken.insert(key.clone()) {
        return header.to_string();
    }
    let i = next.entry(key).or_insert(2);
    loop {
        let name = format!("{header}{i}");
        let low = name.to_lowercase();
        *i += 1;
        if !avoid.contains(&low) && taken.insert(low) {
            return name;
        }
    }
}

/// The names a refresh gives columns headed `texts` (a blank one is left as it is), and whether each
/// is a numbered copy of its header rather than the header itself.
fn numbered_texts(texts: &[String]) -> (Vec<String>, Vec<bool>) {
    let mut taken = HashSet::new();
    let mut next = HashMap::new();
    let names: Vec<String> =
        texts.iter().map(|h| if h.trim().is_empty() { h.clone() } else { numbered(h, &mut next, &mut taken, &HashSet::new()) }).collect();
    let copies = names.iter().zip(texts).map(|(n, h)| n != h).collect();
    (names, copies)
}

/// The cache field names that the cached header texts `cached` stand for.
#[cfg(test)]
pub(crate) fn cached_names(cached: &[String]) -> Vec<String> {
    numbered_texts(cached).0
}

/// The header texts behind the cache field names `names` of a file just read, whose source
/// headers are `headers`. A name that is the header at its position with a number added, beside a
/// name that is that header, is a copy a refresh numbered; a later save must not take it for a
/// header that really ends in a number. The texts always number back to `names`.
pub(super) fn cached_texts(names: &[String], headers: &[String]) -> Vec<String> {
    let known: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
    let mut texts: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(k, name)| {
            headers
                .get(k)
                .filter(|h| !h.trim().is_empty() && known.contains(&h.to_lowercase()))
                .and_then(|h| copy_of(name, h))
                .unwrap_or_else(|| name.clone())
        })
        .collect();
    let same = |a: &[String]| a.len() == names.len() && a.iter().zip(names).all(|(a, n)| a.to_lowercase() == n.to_lowercase());
    // Numbering runs left to right, so only a text that doesn't number back to its name, given the
    // texts before it, becomes that name: the copies after it stay copies.
    let (mut taken, mut next) = (HashSet::new(), HashMap::new());
    for (text, name) in texts.iter_mut().zip(names).filter(|(t, _)| !t.trim().is_empty()) {
        if peek(text, &next, &taken).to_lowercase() != name.to_lowercase() {
            text.clone_from(name);
        }
        numbered(text, &mut next, &mut taken, &HashSet::new());
    }
    if same(&numbered_texts(&texts).0) { texts } else { names.to_vec() }
}

/// What [`numbered`] names `header` next, without taking the name.
fn peek(header: &str, next: &HashMap<String, usize>, taken: &HashSet<String>) -> String {
    let key = header.to_lowercase();
    if !taken.contains(&key) {
        return header.to_string();
    }
    let mut i = next.get(&key).copied().unwrap_or(2);
    loop {
        let name = format!("{header}{i}");
        if !taken.contains(&name.to_lowercase()) {
            return name;
        }
        i += 1;
    }
}

/// The start of `name` when it is `header` (ignoring case) with a number from 2 added.
fn copy_of(name: &str, header: &str) -> Option<String> {
    let (base, n) = (name.get(..header.len())?, name.get(header.len()..)?);
    let numbered = !n.starts_with(['0', '+']) && n.parse::<usize>().is_ok_and(|n| n >= 2);
    (numbered && base.to_lowercase() == header.to_lowercase()).then(|| base.to_string())
}

/// The unique cache field names for source columns with these `headers`. `cached_texts` holds the
/// header texts from the last refresh or load, a repeated header not yet numbered.
pub(super) fn cache_names(headers: &[String], cached_texts: &[String]) -> Vec<String> {
    let (cached, copies) = numbered_texts(cached_texts);
    let cached = cached.as_slice();
    let texts = header_names(headers);
    let fresh = number_repeats(&texts);
    if cached.is_empty() || only_moved(headers, &texts, &fresh, cached) {
        return fresh;
    }
    let mut m = Matcher::new(headers, &texts, cached, &copies);
    m.by_position();
    m.by_header();
    m.by_trimmed_header();
    // What is left is renamed or new.
    if m.same_width {
        for (k, old) in cached.iter().enumerate().filter(|(_, old)| !old.trim().is_empty()) {
            m.claim(k, old);
        }
        m.leftovers();
    }
    m.finish()
}

/// Whether the cached names are the ones a refresh gives these very headers in another column
/// order: nothing was renamed, so every column has the name a refresh gives it now.
fn only_moved(headers: &[String], texts: &[String], fresh: &[String], cached: &[String]) -> bool {
    if cached.len() != fresh.len() {
        return false;
    }
    let place: HashMap<String, usize> = cached.iter().enumerate().map(|(i, n)| (n.to_lowercase(), i)).collect();
    let mut before = vec![String::new(); cached.len()];
    for (k, ((header, text), name)) in headers.iter().zip(texts).zip(fresh).enumerate() {
        let Some(&i) = place.get(&name.to_lowercase()) else { return false };
        // A blank header's name says where it is, not which column it is.
        if header.trim().is_empty() && i != k {
            return false;
        }
        if let Some(b) = before.get_mut(i) {
            b.clone_from(text);
        }
    }
    number_repeats(&before).iter().zip(cached).all(|(a, b)| a.to_lowercase() == b.to_lowercase())
}

struct Matcher<'a> {
    texts: &'a [String],
    /// Lower-case header texts; `None` for a blank header, which has no name to match.
    keys: Vec<Option<String>>,
    /// The headers of `keys`.
    current: HashSet<String>,
    cached: &'a [String],
    /// Whether each cached name is a numbered copy of a repeated header.
    copies: &'a [bool],
    /// First position of each cached name (lower case).
    known: HashMap<String, usize>,
    same_width: bool,
    names: Vec<Option<String>>,
    taken: HashSet<String>,
}

impl<'a> Matcher<'a> {
    fn new(headers: &[String], texts: &'a [String], cached: &'a [String], copies: &'a [bool]) -> Self {
        let keys: Vec<Option<String>> = headers.iter().map(|h| (!h.trim().is_empty()).then(|| h.to_lowercase())).collect();
        let mut known = HashMap::new();
        for (i, n) in cached.iter().enumerate() {
            known.entry(n.to_lowercase()).or_insert(i);
        }
        Matcher {
            texts,
            current: keys.iter().flatten().cloned().collect(),
            keys,
            cached,
            copies,
            known,
            same_width: cached.len() == texts.len(),
            names: vec![None; texts.len()],
            taken: HashSet::new(),
        }
    }

    /// Gives column `k` the cached name `name`, unless it has one or another column has that.
    fn claim(&mut self, k: usize, name: &str) {
        if let Some(slot @ None) = self.names.get_mut(k)
            && self.taken.insert(name.to_lowercase())
        {
            *slot = Some(name.to_string());
        }
    }

    /// Columns not matched yet, with their lower-case headers.
    fn open(&self) -> Vec<(usize, String)> {
        self.keys.iter().zip(&self.names).enumerate().filter(|(_, (_, n))| n.is_none()).filter_map(|(k, (key, _))| Some((k, key.clone()?))).collect()
    }

    /// Whether the cached name `name` at position `at` is a numbered copy of the header `key`: a
    /// refresh numbered it, the header is cached too, and no refresh of this many columns counts
    /// past their number.
    fn is_copy(&self, at: usize, name: &str, key: &str) -> bool {
        self.copies.get(at).copied().unwrap_or(false)
            && name
                .strip_prefix(key)
                .filter(|n| !n.starts_with(['0', '+']))
                .and_then(|n| n.parse::<usize>().ok())
                .is_some_and(|n| (2..=self.cached.len()).contains(&n))
            && self.known.contains_key(key)
    }

    /// Columns whose own header, or a numbered copy of it, is the cached name at their position.
    /// A numbered name that is also a header now belongs to that header.
    fn by_position(&mut self) {
        let cached = self.cached;
        for ((k, text), old) in self.texts.iter().enumerate().zip(cached) {
            if text.to_lowercase() == old.to_lowercase() {
                self.claim(k, text);
            }
        }
        if !self.same_width {
            return;
        }
        for (k, key) in self.open() {
            if let Some(old) = cached.get(k) {
                let low = old.to_lowercase();
                if !self.current.contains(&low) && self.is_copy(k, &low, &key) {
                    self.claim(k, old);
                }
            }
        }
    }

    /// Columns that moved: by header, then equal headers by the numbered copies left over.
    fn by_header(&mut self) {
        let (cached, texts) = (self.cached, self.texts);
        for (k, key) in self.open() {
            if let Some(text) = texts.get(k).filter(|_| self.known.contains_key(&key)) {
                self.claim(k, text);
            }
        }
        let mut next: HashMap<String, usize> = HashMap::new();
        for (k, key) in self.open() {
            if !self.known.contains_key(&key) {
                continue;
            }
            let i = next.entry(key.clone()).or_insert(2);
            while let Some(&at) = self.known.get(&format!("{key}{i}")) {
                let name = format!("{key}{i}");
                *i += 1;
                // The column at that position may just be renamed; then the name stays with it.
                let stays = self.same_width && self.names.get(at).is_some_and(Option::is_none);
                if self.is_copy(at, &name, &key) && !stays && !self.current.contains(&name) && !self.taken.contains(&name) {
                    if let Some(old) = cached.get(at) {
                        self.claim(k, old);
                    }
                    break;
                }
            }
        }
    }

    /// Columns whose header differs from one cached name only in its leading and trailing spaces
    /// (a file may hold either), when that is the only such column and name.
    fn by_trimmed_header(&mut self) {
        let mut columns: HashMap<String, Option<usize>> = HashMap::new();
        for (k, key) in self.open() {
            columns.entry(key.trim().to_string()).and_modify(|c| *c = None).or_insert(Some(k));
        }
        let mut names: HashMap<String, Option<&str>> = HashMap::new();
        for old in self.cached.iter().filter(|n| !self.taken.contains(&n.to_lowercase())) {
            names.entry(old.trim().to_lowercase()).and_modify(|n| *n = None).or_insert(Some(old));
        }
        for (trimmed, k) in columns {
            if let (Some(k), Some(Some(old))) = (k, names.get(&trimmed)) {
                self.claim(k, old);
            }
        }
    }

    /// At the same width, gives the cached names that no column has and that may be a numbered
    /// copy of a header now, in order, to the columns left without one. A file can't say whether
    /// such a name is a copy or a header ending in a number (a copy whose lower-numbered sibling
    /// is gone reads back as the latter), so neither reading may drop its field. A name of no
    /// header now, such as a deleted column's, is still left out.
    fn leftovers(&mut self) {
        let cached = self.cached;
        let left: Vec<&String> =
            cached.iter().filter(|old| !old.trim().is_empty() && !self.taken.contains(&old.to_lowercase()) && self.may_be_copy(old)).collect();
        let mut left = left.into_iter();
        for k in 0..self.names.len() {
            if self.names.get(k).is_some_and(Option::is_none)
                && let Some(old) = left.next()
            {
                self.claim(k, old);
            }
        }
    }

    /// Whether `name` is a header now with a number from 2 added.
    fn may_be_copy(&self, name: &str) -> bool {
        let low = name.to_lowercase();
        let digits = low.bytes().rev().take_while(u8::is_ascii_digit).count();
        (1..=digits).any(|d| {
            low.len().checked_sub(d).and_then(|n| low.get(..n)).is_some_and(|base| self.current.contains(base) && copy_of(&low, base).is_some())
        })
    }

    /// Names the columns that have no cached name. A new name is never a cached one or another
    /// column's header, so no field of the report binds to it.
    fn finish(mut self) -> Vec<String> {
        self.taken.extend(self.known.into_keys());
        let mut next = HashMap::new();
        let (taken, current) = (&mut self.taken, &self.current);
        self.names.into_iter().zip(self.texts).map(|(name, text)| name.unwrap_or_else(|| numbered(text, &mut next, taken, current))).collect()
    }
}
