//! The identity tables shared by all threaded-comment parts in an XLSX workbook.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

use gridcraft_model::{ThreadPerson, Workbook};

use crate::write::{NS_MAIN, NS_THREADED, XML_DECL};
use crate::xml::{encode_xstring, esc_attr};

/// Compare GUIDs by value while retaining their original spelling in XML. Invalid values may
/// be used to connect malformed input in memory but must not be written to a new part.
pub(crate) fn guid_key(s: &str) -> Option<u128> {
    let b = s.as_bytes();
    if b.len() != 38 || b[0] != b'{' || b[37] != b'}' {
        return None;
    }
    let mut value = 0;
    for (i, &c) in b.iter().enumerate().take(37).skip(1) {
        if matches!(i, 9 | 14 | 19 | 24) {
            if c != b'-' {
                return None;
            }
        } else {
            value = (value << 4) | u128::from(char::from(c).to_digit(16)?);
        }
    }
    Some(value)
}

#[derive(Default)]
struct GuidPool {
    reserved: HashSet<u128>,
    next: u64,
}

impl GuidPool {
    fn generate(&mut self, family: u16) -> String {
        loop {
            self.next += 1;
            let seq = self.next & 0xFFFF_FFFF_FFFF;
            let key = (0x4000_u128 << 64) | (u128::from(family) << 48) | u128::from(seq);
            if self.reserved.insert(key) {
                return format!("{{00000000-0000-4000-{family:04X}-{seq:012X}}}");
            }
        }
    }
}

pub(crate) struct ThreadedOut {
    comments: GuidPool,
    claimed_comments: HashSet<u128>,
    people: GuidPool,
    imported_people: BTreeMap<u128, (String, ThreadPerson)>,
    local_people: BTreeMap<String, String>,
}

impl ThreadedOut {
    pub(crate) fn new(wb: &Workbook) -> Self {
        let mut out = Self {
            comments: GuidPool::default(),
            claimed_comments: HashSet::new(),
            people: GuidPool::default(),
            imported_people: BTreeMap::new(),
            local_people: BTreeMap::new(),
        };
        // Reserve all imported identifiers before generating any; a new comment/person earlier
        // in the workbook must not take the ID of an existing one later in it.
        for entry in wb.sheets.iter().flat_map(|s| s.comments.values()).flat_map(|c| c.iter()).flat_map(|c| c.thread_entries.iter().flatten()) {
            if let Some(id) = entry.id.as_deref().and_then(guid_key) {
                out.comments.reserved.insert(id);
            }
            if let Some(id) = entry.person.as_ref().and_then(|p| guid_key(&p.id)) {
                out.people.reserved.insert(id);
            }
        }
        out
    }

    pub(crate) fn comment_id<'a>(&mut self, id: Option<&'a str>) -> Cow<'a, str> {
        if let Some((text, key)) = id.and_then(|s| guid_key(s).map(|k| (s, k)))
            && self.claimed_comments.insert(key)
        {
            return Cow::Borrowed(text);
        }
        // Local comments and copies of imported ones need a distinct ID in the output file.
        Cow::Owned(self.comments.generate(0x8001))
    }

    pub(crate) fn person_id<'a>(&'a mut self, name: &str, person: Option<&'a ThreadPerson>) -> &'a str {
        if let Some((person, key)) = person.and_then(|p| guid_key(&p.id).map(|k| (p, k))) {
            self.imported_people.entry(key).or_insert_with(|| (name.to_owned(), person.clone()));
            return &person.id;
        }
        if !self.local_people.contains_key(name) {
            self.local_people.insert(name.to_owned(), self.people.generate(0x8002));
        }
        &self.local_people[name]
    }

    pub(crate) fn people_xml(&self) -> Option<String> {
        if self.local_people.is_empty() && self.imported_people.is_empty() {
            return None;
        }
        let mut xml = format!("{XML_DECL}<personList xmlns=\"{NS_THREADED}\" xmlns:x=\"{NS_MAIN}\">");
        for (name, person) in self.imported_people.values() {
            write_person(&mut xml, name, &person.id, person.user_id.as_deref(), person.provider_id.as_deref());
        }
        for (name, id) in &self.local_people {
            write_person(&mut xml, name, id, Some(name), Some("None"));
        }
        xml.push_str("</personList>");
        Some(xml)
    }
}

fn write_person(xml: &mut String, name: &str, id: &str, user_id: Option<&str>, provider_id: Option<&str>) {
    let _ = write!(xml, "<person displayName=\"{}\" id=\"{id}\"", esc_attr(&encode_xstring(name)));
    for (key, value) in [("userId", user_id), ("providerId", provider_id)] {
        if let Some(value) = value {
            let _ = write!(xml, " {key}=\"{}\"", esc_attr(&encode_xstring(value)));
        }
    }
    xml.push_str("/>");
}
