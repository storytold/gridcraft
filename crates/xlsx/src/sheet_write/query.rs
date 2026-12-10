//! Reconcile a preserved query table with the columns that its worksheet will write.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gridcraft_model::preserved::{PreservedQueryColumn, PreservedQueryTable};
use gridcraft_model::{Sheet, Table};
use quick_xml::events::{BytesDecl, BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::{NsReader, Writer};

use crate::write::{CT_QUERY_TABLE, NS_MAIN, Out, Rels};

pub(super) struct QueryBinding<'a> {
    pub index: usize,
    pub source: &'a PreservedQueryTable,
    pub original: Vec<Option<&'a PreservedQueryColumn>>,
    ids: Vec<u32>,
}

impl<'a> QueryBinding<'a> {
    pub fn find(sheet: &'a Sheet, table: &Table) -> Option<Self> {
        let xml = table.query_table.as_ref()?;
        let (index, source) = sheet.preserved.as_deref()?.query_tables.iter().enumerate().find(|(_, q)| Arc::ptr_eq(&q.xml, xml))?;
        let original = match_columns(&source.columns, table);
        // Keep non-positional IDs, which query XML or another kept attachment may refer to.
        // When the original IDs were positional, continue numbering them by output position.
        let positional = source.columns.iter().enumerate().all(|(i, c)| c.id == i as u32 + 1);
        let mut used: HashSet<_> = source.columns.iter().filter(|_| !positional).map(|c| c.id).collect();
        let mut next = used.iter().copied().max().unwrap_or(0);
        let ids = original
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if positional {
                    i as u32 + 1
                } else if let Some(c) = c {
                    c.id
                } else {
                    loop {
                        next = next.wrapping_add(1).max(1);
                        if used.insert(next) {
                            break next;
                        }
                    }
                }
            })
            .collect();
        Some(Self { index, source, original, ids })
    }
}

/// Only surviving source columns can carry their original field links or Excel UIDs.
fn match_columns<'a>(file: &'a [PreservedQueryColumn], table: &Table) -> Vec<Option<&'a PreservedQueryColumn>> {
    let mut by_id: HashMap<_, _> = file.iter().map(|c| (c.id, c)).collect();
    (0..table.range.width() as usize).map(|i| by_id.remove(&table.columns.get(i)?.query_source_id?)).collect()
}

pub(super) fn column_id(bound: Option<&QueryBinding<'_>>, index: usize) -> u32 {
    bound.map_or(index as u32 + 1, |b| b.ids[index])
}

pub(super) fn write_query(out: &mut Out, owner: &str, ordinal: u32, query: &str, table: &Table, bound: Option<&QueryBinding<'_>>) {
    let links = QueryColumns::new(table, bound);
    // Only allocate new XML for a real edit; the original (possibly UTF-16) survives unchanged.
    let replacement = walk_query_fields(query, &links, None, bound.is_none())
        .filter(|(_, _, changed)| *changed)
        .and_then(|(_, counts, _)| walk_query_fields(query, &links, Some(&counts), bound.is_none()).map(|(xml, _, _)| xml));
    if let Some(bound) = bound {
        crate::passthrough::write_query_attachment(out, owner, bound.source, replacement);
    } else {
        let path = out.kept.claim(&format!("xl/queryTables/queryTable{ordinal}.xml"));
        out.part(&path, Some(CT_QUERY_TABLE), replacement.unwrap_or_else(|| query.as_bytes().to_vec()));
        let mut rels = Rels::default();
        rels.add("queryTable", &format!("/{path}"));
        out.part(&format!("xl/tables/_rels/table{ordinal}.xml.rels"), None, rels.xml().into_bytes());
    }
}

struct QueryColumns {
    by_field: HashMap<u32, u32>,
    reverse: HashMap<u32, u32>,
    original_fields: HashSet<u32>,
}

impl QueryColumns {
    fn new(table: &Table, bound: Option<&QueryBinding<'_>>) -> Self {
        Self {
            by_field: table
                .columns
                .iter()
                .take(table.range.width() as usize)
                .enumerate()
                .filter_map(|(i, c)| Some((c.query_field_id?, column_id(bound, i))))
                .collect(),
            reverse: bound
                .into_iter()
                .flat_map(|b| b.original.iter().zip(&b.ids))
                .filter_map(|(c, &id)| Some((c.filter(|c| c.query_field_id.is_none())?.id, id)))
                .collect(),
            original_fields: bound.into_iter().flat_map(|b| &b.source.columns).filter_map(|c| c.query_field_id).collect(),
        }
    }

    /// `None`: the column was removed. `Some(None)`: a field with no worksheet column, e.g. a
    /// clipped field not displayed in the worksheet.
    fn target(&self, field: Option<u32>, column: Option<u32>) -> Option<Option<u32>> {
        if let Some(id) = field.and_then(|id| self.by_field.get(&id)).or_else(|| column.and_then(|id| self.reverse.get(&id))) {
            return Some(Some(*id));
        }
        (column.is_none_or(|id| id == 0) && field.is_none_or(|id| !self.original_fields.contains(&id))).then_some(None)
    }
}

/// Extensions may contain the same names; only edit direct SpreadsheetML children of the query hierarchy.
fn query_level(parent: Option<u8>, local: &str, spreadsheet: bool) -> u8 {
    if !spreadsheet {
        return 0;
    }
    match (parent, local) {
        (None, "queryTable") => 1,
        (Some(1), "queryTableRefresh") => 2,
        (Some(2), "queryTableFields") => 3,
        (Some(3), "queryTableField") => 4,
        _ => 0,
    }
}

/// First count kept fields and detect edits, then (if needed) write the revised XML.
fn walk_query_fields(query: &str, links: &QueryColumns, counts: Option<&[usize]>, new_part: bool) -> Option<(Vec<u8>, Vec<usize>, bool)> {
    let mut reader = NsReader::from_reader(query.as_bytes());
    let mut writer = Writer::new(Vec::new());
    let mut ancestors = Vec::new();
    let mut found = Vec::new();
    let mut declared = Vec::new();
    let mut dropped = 0usize;
    let mut changed = false;
    loop {
        let (ns, event) = reader.read_resolved_event().ok()?;
        if matches!(event, Event::Eof) {
            break;
        }
        if dropped > 0 {
            match event {
                Event::Start(_) => dropped += 1,
                Event::End(_) => dropped -= 1,
                _ => {}
            }
            continue;
        }
        let open = matches!(event, Event::Start(_));
        let out = match event {
            Event::Start(mut e) | Event::Empty(mut e) => {
                let level =
                    query_level(ancestors.last().copied(), e.local_name().as_ref(), matches!(ns, ResolveResult::Bound(n) if n.as_ref() == NS_MAIN));
                if level == 3 {
                    let count = attr_u32(&e, "count");
                    if let Some((actual, _)) = counts.and_then(|list| list.get(found.len())).zip(count).filter(|(actual, n)| **actual != *n as usize)
                    {
                        e = set_attr(&e, "count", &actual.to_string());
                    }
                    found.push(0usize);
                    declared.push(count);
                } else if level == 4 {
                    let column = attr_u32(&e, "tableColumnId");
                    let Some(target) = links.target(attr_u32(&e, "id"), column) else {
                        changed = true;
                        dropped = usize::from(open);
                        continue;
                    };
                    *found.last_mut()? += 1;
                    if let Some(id) = target.filter(|id| Some(*id) != column) {
                        changed = true;
                        if counts.is_some() {
                            e = set_attr(&e, "tableColumnId", &id.to_string());
                        }
                    }
                }
                if open {
                    ancestors.push(level);
                    Event::Start(e)
                } else {
                    Event::Empty(e)
                }
            }
            Event::End(e) => {
                ancestors.pop()?;
                Event::End(e)
            }
            Event::Decl(decl) if decl.encoding().transpose().ok()?.is_some_and(|e| !e.eq_ignore_ascii_case("UTF-8")) => {
                changed |= new_part;
                if counts.is_some() {
                    let version = decl.version().ok()?;
                    let standalone = decl.standalone().transpose().ok()?;
                    Event::Decl(BytesDecl::new(&version, Some("UTF-8"), standalone.as_deref()))
                } else {
                    Event::Decl(decl)
                }
            }
            other => other,
        };
        if counts.is_some() {
            writer.write_event(out).ok()?;
        }
    }
    changed |= declared.into_iter().zip(&found).any(|(n, actual)| n.is_some_and(|n| n as usize != *actual));
    (ancestors.is_empty() && dropped == 0).then(|| (writer.into_inner(), found, changed))
}

fn attr_u32(e: &BytesStart<'_>, key: &str) -> Option<u32> {
    let attr = e.try_get_attribute(key).ok()??;
    quick_xml::escape::unescape(&attr.value).ok()?.trim().parse().ok()
}

/// Replace one attribute in order, or add it if missing.
fn set_attr(e: &BytesStart<'_>, key: &str, value: &str) -> BytesStart<'static> {
    let mut out = BytesStart::new(e.name().as_ref().to_owned());
    let mut set = false;
    for a in e.attributes().flatten() {
        if a.key.as_ref() == key {
            out.push_attribute((key, value));
            set = true;
        } else {
            out.push_attribute(a);
        }
    }
    if !set {
        out.push_attribute((key, value));
    }
    out
}
