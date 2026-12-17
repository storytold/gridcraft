use std::collections::HashMap;

use super::*;

use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::{NsReader, Writer};

/// The most characters a table name holds.
const MAX_TABLE_NAME: usize = 255;

/// `name` as a valid table name: letters, digits, `_` and `.`, starting with a letter, `_` or `\`,
/// and not a cell reference (Microsoft "Names in formulas" rules), or `Table{n}` when it can't be
/// one. A name that passes is written as the model holds it, as formulas name the table so.
fn sanitized_table_name(name: &str, n: u32) -> String {
    let s: String =
        name.chars().enumerate().map(|(i, c)| if c.is_alphanumeric() || c == '_' || c == '.' || (i == 0 && c == '\\') { c } else { '_' }).collect();
    if s.is_empty() || !s.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '\\') || gridcraft_core::CellRef::parse(&s).is_some() {
        return format!("Table{n}");
    }
    s
}

/// Whether `name` reads as an R1C1 reference: `R`, `C`, `RC`, `R2`, `C3`, `R1C1`, in any case.
fn is_r1c1(name: &str) -> bool {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let mut rest = name;
    if let Some(r) = rest.strip_prefix(['R', 'r']) {
        rest = r.get(digits(r)..).unwrap_or("");
    }
    if let Some(c) = rest.strip_prefix(['C', 'c']) {
        rest = c.get(digits(c)..).unwrap_or("");
    }
    rest.is_empty() && !name.is_empty()
}

/// Whether `name` is a valid table name as it is.
pub(super) fn is_table_name(name: &str) -> bool {
    sanitized_table_name(name, 0) == name
}

/// Valid table name ([`sanitized_table_name`]) that `used` does not hold, ignoring ASCII case,
/// with a number after it when needed, after `_` when the number alone would make a cell or R1C1
/// reference (`ABC2`, `R2`); added to `used`. A name it makes, valid or numbered, holds at most
/// [`MAX_TABLE_NAME`] characters.
pub(super) fn table_name(name: &str, used: &mut HashSet<String>, n: u32) -> String {
    let mut s = sanitized_table_name(name, n);
    if s != name {
        s = s.chars().take(MAX_TABLE_NAME).collect();
        // Cut short, it may have lost every `_` that kept it from reading as R1C1.
        if is_r1c1(&s) {
            s = format!("Table{n}");
        }
    }
    let mut out = s.clone();
    let mut k = 2u32;
    while !used.insert(out.to_ascii_lowercase()) {
        let k_text = k.to_string();
        let base: String = s.chars().take(MAX_TABLE_NAME - k_text.len() - 1).collect();
        out = format!("{base}{k_text}");
        if !is_table_name(&out) || is_r1c1(&out) {
            out = format!("{base}_{k_text}");
        }
        k += 1;
    }
    out
}

/// Column names for a table: one per column of its range, unique and non-empty.
pub(super) fn table_columns(t: &Table) -> Vec<String> {
    let w = t.range.width() as usize;
    let mut used = HashSet::new();
    // The next suffix to try per lowercased base, so repeated headers don't retry every suffix
    // already handed out.
    let mut next: HashMap<String, u32> = HashMap::new();
    (0..w)
        .map(|i| {
            let base = t.columns.get(i).map(|c| c.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("Column{}", i + 1));
            let lower = base.to_lowercase();
            if used.insert(lower.clone()) {
                return base;
            }
            let k = next.entry(lower).or_insert(2);
            loop {
                let name = format!("{base}{k}");
                *k += 1;
                if used.insert(name.to_lowercase()) {
                    return name;
                }
            }
        })
        .collect()
}

fn filter_operator(op: &str) -> &'static str {
    match op.trim() {
        "<" => " operator=\"lessThan\"",
        "<=" => " operator=\"lessThanOrEqual\"",
        "<>" => " operator=\"notEqual\"",
        ">=" => " operator=\"greaterThanOrEqual\"",
        ">" => " operator=\"greaterThan\"",
        _ => "",
    }
}

const GC_FILTER_EXT_URI: &str = "{D7C4E9A1-2943-4B8E-9A11-6F8B2C4D5E01}";
const GC_FILTER_NS: &str = "https://gridcraft.app/ns/spreadsheetml/2026/filter";

pub(super) fn autofilter_xml(range: RangeRef, criteria: &[(u32, FilterCriterion)], out: &mut Out) -> String {
    let mut s = format!("<autoFilter ref=\"{}\"", range.a1());
    if criteria.is_empty() {
        s.push_str("/>");
        return s;
    }
    s.push('>');
    for (col, c) in criteria {
        let _ = write!(s, "<filterColumn colId=\"{col}\">");
        match c {
            FilterCriterion::Values { values, blanks, .. } => {
                let _ = write!(s, "<filters{}>", if *blanks { " blank=\"1\"" } else { "" });
                for v in values {
                    let _ = write!(s, "<filter val=\"{}\"/>", esc_attr(v));
                }
                s.push_str("</filters>");
            }
            FilterCriterion::Custom { a, b, and } => {
                let _ = write!(s, "<customFilters{}>", if *and { " and=\"1\"" } else { "" });
                for (op, v) in std::iter::once(a).chain(b.iter()) {
                    let _ = write!(s, "<customFilter{} val=\"{}\"/>", filter_operator(op), esc_attr(v));
                }
                s.push_str("</customFilters>");
            }
            FilterCriterion::Top10 { bottom, percent, count } => {
                let _ =
                    write!(s, "<top10{}{} val=\"{count}\"/>", if *bottom { " top=\"0\"" } else { "" }, if *percent { " percent=\"1\"" } else { "" });
            }
            FilterCriterion::AboveAverage(above) => {
                let _ = write!(s, "<dynamicFilter type=\"{}\"/>", if *above { "aboveAverage" } else { "belowAverage" });
            }
            FilterCriterion::FillColor(c) => {
                let st = Style { fill: gridcraft_model::Fill::solid(*c), ..Default::default() };
                let _ = write!(s, "<colorFilter dxfId=\"{}\"/>", dxf_id(&mut out.dxfs, &st));
            }
            FilterCriterion::FontColor(c) => {
                let mut st = Style::default();
                st.font.color = *c;
                let _ = write!(s, "<colorFilter dxfId=\"{}\" cellColor=\"0\"/>", dxf_id(&mut out.dxfs, &st));
            }
            FilterCriterion::Icon { set, id } => {
                let _ = write!(s, "<iconFilter iconSet=\"{}\"", esc_attr(set));
                if let Some(id) = id {
                    let _ = write!(s, " iconId=\"{id}\"");
                }
                s.push_str("/>");
            }
        }
        s.push_str("</filterColumn>");
    }
    let ext_cols: Vec<(u32, &[String])> = criteria
        .iter()
        .filter_map(|(col, c)| match c {
            FilterCriterion::Values { identities, .. } if !identities.is_empty() => Some((*col, identities.as_slice())),
            _ => None,
        })
        .collect();
    if !ext_cols.is_empty() {
        let _ = write!(s, "<extLst><ext uri=\"{GC_FILTER_EXT_URI}\" xmlns:gc=\"{GC_FILTER_NS}\"><gc:identities>");
        for (col, ids) in ext_cols {
            let _ = write!(s, "<gc:col colId=\"{col}\">");
            for id in ids {
                let _ = write!(s, "<gc:i v=\"{}\"/>", esc_attr(id));
            }
            s.push_str("</gc:col>");
        }
        s.push_str("</gc:identities></ext></extLst>");
    }
    s.push_str("</autoFilter>");
    s
}

/// Rewrites a retained query table part for the columns as saved. Each `queryTableField` takes its
/// column's new `tableColumn` id, linked through the field id a column keeps
/// (`TableColumn::query_field_id`). A field whose column is gone is dropped, and the count follows.
pub(super) fn remap_query_fields(query: &str, t: &Table) -> String {
    let new_id: HashMap<u32, u32> = t.columns.iter().enumerate().filter_map(|(i, c)| Some((c.query_field_id?, u32::try_from(i + 1).ok()?))).collect();
    let Some((_, counts)) = walk_query_fields(query, &new_id, None) else { return query.to_string() };
    walk_query_fields(query, &new_id, Some(&counts)).map(|(xml, _)| xml).unwrap_or_else(|| query.to_string())
}

/// The only elements we edit are direct SpreadsheetML children of the query-table hierarchy.
/// Extensions can contain unrelated elements with exactly the same local names.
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

/// First pass counts retained fields in each container; the second writes those counts and fields.
fn walk_query_fields(query: &str, new_id: &HashMap<u32, u32>, counts: Option<&[usize]>) -> Option<(String, Vec<usize>)> {
    let mut reader = NsReader::from_reader(query.as_bytes());
    let mut writer = Writer::new(Vec::new());
    let mut buf = Vec::new();
    let mut ancestors = Vec::new();
    let mut found = Vec::new();
    let mut container = 0usize;
    let mut dropped = 0usize;
    loop {
        buf.clear();
        let (namespace, event) = reader.read_resolved_event_into(&mut buf).ok()?;
        let spreadsheet = matches!(namespace, ResolveResult::Bound(ns) if ns.as_ref() == NS_MAIN);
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
        let empty = matches!(&event, Event::Empty(_));
        let out = match event {
            Event::Start(e) | Event::Empty(e) => {
                let level = query_level(ancestors.last().copied(), e.local_name().as_ref(), spreadsheet);
                let mut element = e.to_owned();
                if level == 3 {
                    found.push(0usize);
                    if let Some(counts) = counts {
                        element = set_attr(&e, "count", &counts.get(container)?.to_string());
                    }
                    container += 1;
                } else if level == 4 {
                    match query_field_el(&e, new_id) {
                        Some(field) => {
                            *found.last_mut()? += 1;
                            element = field;
                        }
                        None => {
                            if !empty {
                                dropped = 1;
                            }
                            continue;
                        }
                    }
                }
                if empty {
                    Event::Empty(element)
                } else {
                    ancestors.push(level);
                    Event::Start(element)
                }
            }
            Event::End(e) => {
                ancestors.pop()?;
                Event::End(e)
            }
            other => other,
        };
        writer.write_event(out).ok()?;
    }
    if !ancestors.is_empty() {
        return None;
    }
    Some((String::from_utf8(writer.into_inner()).ok()?, found))
}

/// A `queryTableField` with its `tableColumnId` set to its column's new id; None when the column is gone.
fn query_field_el(e: &BytesStart, new_id: &HashMap<u32, u32>) -> Option<BytesStart<'static>> {
    let id = e.attributes().flatten().find(|a| a.key.as_ref() == "id")?;
    let new = new_id.get(&id.value.trim().parse::<u32>().ok()?)?;
    Some(set_attr(e, "tableColumnId", &new.to_string()))
}

/// The element with attribute `key` set to `value`, every other attribute kept in order.
fn set_attr(e: &BytesStart, key: &str, value: &str) -> BytesStart<'static> {
    let mut out = e.to_owned();
    out.clear_attributes();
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

/// The criteria saved in a table's `<autoFilter>`: its own, plus those of a sheet AutoFilter
/// that starts on the table's header row. GridCraft filters a table through the sheet
/// AutoFilter, but a file can't hold a sheet AutoFilter that overlaps a table (the sheet element
/// is left out), so without this the criteria would be lost and the rows they hide would reopen
/// as rows hidden by hand, which SUBTOTAL 1-11 counts.
pub(super) fn table_filter(sheet: &Sheet, t: &Table) -> Vec<(u32, FilterCriterion)> {
    let mut criteria = t.filter.clone();
    let Some(af) = sheet.autofilter.as_ref().filter(|af| {
        t.header_row
            && t.filter_button
            && af.range.start.row == t.range.start.row
            && af.range.intersects(&t.range)
            && t.data_range().is_some_and(|d| af.range.end.row >= d.end.row)
    }) else {
        return criteria;
    };
    for (off, c) in &af.criteria {
        let Some(col) = af.range.start.col.checked_add(*off).and_then(|abs| abs.checked_sub(t.range.start.col)) else { continue };
        if col < t.range.width() {
            criteria.retain(|(o, _)| *o != col);
            criteria.push((col, c.clone()));
        }
    }
    criteria.sort_by_key(|(o, _)| *o);
    criteria
}

pub(super) fn table_xml(t: &Table, cols: &[String], name: &str, id: u32, filter: &[(u32, FilterCriterion)], out: &mut Out) -> String {
    let mut s =
        format!("{XML_DECL}<table xmlns=\"{NS_MAIN}\" id=\"{id}\" name=\"{0}\" displayName=\"{0}\" ref=\"{1}\"", esc_attr(name), t.range.a1());
    if !t.header_row {
        s.push_str(" headerRowCount=\"0\"");
    }
    if t.totals_row {
        s.push_str(" totalsRowCount=\"1\"");
    } else {
        s.push_str(" totalsRowShown=\"0\"");
    }
    // `queryTable` needs its part: without it the table is plain.
    if let Some(ty) = t.table_type.as_ref().filter(|ty| *ty != "queryTable" || t.query_table.is_some()) {
        let _ = write!(s, " tableType=\"{}\"", esc_attr(ty));
    }
    if let Some(c) = written_connection_id(t) {
        let _ = write!(s, " connectionId=\"{c}\"");
    }
    s.push('>');
    if t.header_row && t.filter_button {
        let end_row = if t.totals_row { t.range.end.row.saturating_sub(1).max(t.range.start.row) } else { t.range.end.row };
        let r = RangeRef::new(t.range.start, CellRef::new(end_row, t.range.end.col));
        s.push_str(&autofilter_xml(r, filter, out));
    }
    let _ = write!(s, "<tableColumns count=\"{}\">", cols.len());
    for (i, name) in cols.iter().enumerate() {
        let col = t.columns.get(i);
        let _ = write!(s, "<tableColumn id=\"{}\"", i + 1);
        if let Some(u) = col.and_then(|c| c.unique_name.as_ref()) {
            let _ = write!(s, " uniqueName=\"{}\"", esc_attr(u));
        }
        let _ = write!(s, " name=\"{}\"", esc_attr(&encode_xstring(name)));
        if t.query_table.is_some()
            && let Some(f) = col.and_then(|c| c.query_field_id)
        {
            let _ = write!(s, " queryTableFieldId=\"{f}\"");
        }
        let totals = col.map(|c| c.totals).unwrap_or_default();
        // A hidden Total Row keeps each column's calculation, as Excel's files do: turning the row
        // back on restores it (#4296). The reader takes them whether the row is shown or not.
        let f = match totals {
            TotalsFn::None => None,
            TotalsFn::Average => Some("average"),
            TotalsFn::Count => Some("count"),
            TotalsFn::CountNums => Some("countNums"),
            TotalsFn::Max => Some("max"),
            TotalsFn::Min => Some("min"),
            TotalsFn::Sum => Some("sum"),
            TotalsFn::StdDev => Some("stdDev"),
            TotalsFn::Var => Some("var"),
            TotalsFn::Custom => Some("custom"),
        };
        if let Some(f) = f {
            let _ = write!(s, " totalsRowFunction=\"{f}\"");
        } else if let Some(l) = col.and_then(|c| c.totals_label.as_ref()) {
            let _ = write!(s, " totalsRowLabel=\"{}\"", esc_attr(l));
        }
        let calc = col.and_then(|c| c.formula.as_ref()).filter(|f| !f.is_empty());
        let custom = if totals == TotalsFn::Custom { col.and_then(|c| c.totals_label.as_ref()) } else { None };
        let xml = col.and_then(|c| c.xml.as_ref());
        if calc.is_none() && custom.is_none() && xml.is_none() {
            s.push_str("/>");
            continue;
        }
        s.push('>');
        if let Some(f) = calc {
            let _ = write!(s, "<calculatedColumnFormula>{}</calculatedColumnFormula>", esc(&text_to_file(f)));
        }
        if let Some(f) = custom {
            let _ = write!(s, "<totalsRowFormula>{}</totalsRowFormula>", esc(&text_to_file(f)));
        }
        if let Some(x) = xml {
            let _ = write!(s, "<xmlColumnPr mapId=\"{}\" xpath=\"{}\"", x.map_id, esc_attr(&x.xpath));
            if x.denormalized {
                s.push_str(" denormalized=\"1\"");
            }
            let _ = write!(s, " xmlDataType=\"{}\"/>", esc_attr(&x.data_type));
        }
        s.push_str("</tableColumn>");
    }
    s.push_str("</tableColumns>");
    s.push_str("<tableStyleInfo");
    if !t.style.is_empty() {
        let _ = write!(s, " name=\"{}\"", esc_attr(&t.style));
    }
    let _ = write!(
        s,
        " showFirstColumn=\"{}\" showLastColumn=\"{}\" showRowStripes=\"{}\" showColumnStripes=\"{}\"/></table>",
        t.first_col as u8, t.last_col as u8, t.banded_rows as u8, t.banded_cols as u8
    );
    s
}

pub(super) type ThreadIds = BTreeMap<CellRef, Vec<Vec<String>>>;

struct ThreadRef<'a> {
    author: &'a str,
    text: &'a str,
    replies: &'a [(String, String)],
    resolved: bool,
    dates: &'a [String],
}

fn threads(comment: &gridcraft_model::Comment) -> impl Iterator<Item = ThreadRef<'_>> {
    comment
        .other_threads
        .iter()
        .map(|thread| ThreadRef {
            author: &thread.author,
            text: &thread.text,
            replies: &thread.replies,
            resolved: thread.resolved,
            dates: &thread.dates,
        })
        .chain(std::iter::once(ThreadRef {
            author: &comment.author,
            text: &comment.text,
            replies: &comment.replies,
            resolved: comment.resolved,
            dates: &comment.dates,
        }))
}

/// IDs per cell and thread, with the root first and one ID per reply. These deterministic
/// GUID-shaped values are unique within the file.
pub(super) fn thread_ids(sheet: &Sheet, si: usize) -> ThreadIds {
    let mut seq: u64 = 0;
    let mut ids = BTreeMap::new();
    for (cell, c) in sheet.comments.iter().filter(|(_, c)| c.threaded) {
        let v = threads(c)
            .map(|thread| {
                (0..=thread.replies.len())
                    .map(|_| {
                        seq += 1;
                        format!("{{{:08X}-0000-4000-8001-{:012X}}}", si as u64 & 0xFFFF_FFFF, seq & 0xFFFF_FFFF_FFFF)
                    })
                    .collect()
            })
            .collect();
        ids.insert(*cell, v);
    }
    ids
}

pub(super) fn comments_xml(sheet: &Sheet, ids: &ThreadIds) -> String {
    let mut authors: Vec<String> = vec![];
    let mut author_ids = HashMap::new();
    let mut list = String::new();
    // Excel reconciles each thread with its own legacy placeholder, even when several
    // share a cell. An ordinary note still uses its original author.
    let mut append = |cell: &CellRef, author: &str, text: &str, replies: &[(String, String)], id: Option<&str>, preserved: Option<&str>| {
        let author = id.map_or_else(|| author.to_string(), |id| format!("tc={id}"));
        let aid = *author_ids.entry(author.clone()).or_insert_with(|| {
            let aid = authors.len();
            authors.push(author);
            aid
        });
        let link = id.map_or_else(String::new, |id| format!(" shapeId=\"0\" xr:uid=\"{id}\""));
        let _ = write!(list, "<comment ref=\"{}\" authorId=\"{aid}\"{link}>", cell.a1());
        if let Some(preserved) = preserved {
            list.push_str(preserved);
        } else {
            let mut text = text.to_string();
            for (who, reply) in replies {
                let _ = write!(text, "\n{who}: {reply}");
            }
            let _ = write!(list, "<text><r>{}</r></text>", crate::xml::t_el(&text));
        }
        list.push_str("</comment>");
    };
    for (cell, c) in &sheet.comments {
        if let Some(cell_ids) = ids.get(cell) {
            for (thread, thread_ids) in threads(c).zip(cell_ids) {
                append(cell, thread.author, thread.text, thread.replies, thread_ids.first().map(String::as_str), None);
            }
        } else {
            let preserved = c
                .preserved_note_text
                .as_deref()
                .filter(|preserved| !c.threaded && c.replies.is_empty() && preserved.author == c.author && preserved.text == c.text)
                .map(|preserved| preserved.xml.as_str());
            append(cell, &c.author, &c.text, &c.replies, None, preserved);
        }
    }
    let mut s = if ids.is_empty() {
        format!("{XML_DECL}<comments xmlns=\"{NS_MAIN}\"><authors>")
    } else {
        format!(
            "{XML_DECL}<comments xmlns=\"{NS_MAIN}\" xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" mc:Ignorable=\"xr\" xmlns:xr=\"http://schemas.microsoft.com/office/spreadsheetml/2014/revision\"><authors>"
        )
    };
    for a in &authors {
        let _ = write!(s, "<author>{}</author>", esc(a));
    }
    s.push_str("</authors><commentList>");
    s.push_str(&list);
    s.push_str("</commentList></comments>");
    s
}

/// `2024-05-01T09:30:00` with optional fraction and zone: what `dT` (xsd:dateTime) accepts.
/// Anything else is left out rather than written into the file.
fn iso_datetime(d: &str) -> bool {
    let b = d.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    d.len() <= 40
        && digits(0..4)
        && b.get(4) == Some(&b'-')
        && digits(5..7)
        && b.get(7) == Some(&b'-')
        && digits(8..10)
        && b.get(10) == Some(&b'T')
        && digits(11..13)
        && b.get(13) == Some(&b':')
        && digits(14..16)
        && b.get(16) == Some(&b':')
        && digits(17..19)
        && b.get(19..).is_some_and(|rest| rest.iter().all(|c| c.is_ascii_digit() || b".:+-Z".contains(c)))
}

/// `xl/threadedComments/threadedCommentN.xml`: each thread, then its replies (`parentId`).
pub(super) fn threaded_xml(sheet: &Sheet, ids: &ThreadIds, persons: &mut Vec<String>) -> String {
    let mut person = |name: &str| {
        let i = persons.iter().position(|p| p == name).unwrap_or_else(|| {
            persons.push(name.to_string());
            persons.len() - 1
        });
        crate::write::person_guid(i)
    };
    let mut s = format!("{XML_DECL}<ThreadedComments xmlns=\"{NS_THREADED}\" xmlns:x=\"{NS_MAIN}\">");
    for (cell, cell_ids) in ids {
        let Some(c) = sheet.comments.get(cell) else { continue };
        for (thread, ids) in threads(c).zip(cell_ids) {
            let entries = std::iter::once((thread.author, thread.text)).chain(thread.replies.iter().map(|(a, t)| (a.as_str(), t.as_str())));
            for (k, ((author, text), own)) in entries.zip(ids).enumerate() {
                let date = match thread.dates.get(k).filter(|d| iso_datetime(d)) {
                    Some(d) => format!(" dT=\"{}\"", esc_attr(d)),
                    None => String::new(),
                };
                let tail = match (k, ids.first()) {
                    (0, _) if thread.resolved => " done=\"1\"".to_string(),
                    (0, _) | (_, None) => String::new(),
                    (_, Some(parent)) => format!(" parentId=\"{parent}\""),
                };
                let _ = write!(
                    s,
                    "<threadedComment ref=\"{}\"{date} personId=\"{}\" id=\"{own}\"{tail}><text>{}</text></threadedComment>",
                    cell.a1(),
                    person(author),
                    esc(text)
                );
            }
        }
    }
    s.push_str("</ThreadedComments>");
    s
}

/// A protection password hash as attributes, each name preceded by `prefix` (see
/// [`crate::sheet_read::read_password`]).
pub(crate) fn password_attrs(h: &gridcraft_model::PasswordHash, prefix: &str) -> String {
    let name = |base: &str| crate::sheet_read::password_attr(prefix, base);
    // A SHA-256 digest alone (OpenDocument's form) has no Excel form: the protection is kept
    // without its password. A password set in GridCraft writes its Excel form.
    let Some(h) = h.excel() else { return String::new() };
    match h {
        gridcraft_model::PasswordHash::Sha256Digest(_) | gridcraft_model::PasswordHash::Both { .. } => String::new(),
        gridcraft_model::PasswordHash::Legacy(h) => format!(" {}=\"{h:04X}\"", name("password")),
        gridcraft_model::PasswordHash::Iterated { algorithm, hash, salt, spin_count } => format!(
            " {}=\"{}\" {}=\"{}\" {}=\"{}\" {}=\"{spin_count}\"",
            name("algorithmName"),
            esc_attr(algorithm),
            name("hashValue"),
            esc_attr(hash),
            name("saltValue"),
            esc_attr(salt),
            name("spinCount")
        ),
    }
}

/// Allow Edit Ranges: `<protectedRanges>` (after `sheetProtection`).
pub(super) fn protected_ranges_xml(sheet: &Sheet) -> String {
    let mut s = String::new();
    for r in sheet.edit_ranges.iter().filter(|r| !r.ranges.is_empty()) {
        let sqref: Vec<String> = r.ranges.iter().map(|x| x.a1()).collect();
        let _ = write!(s, "<protectedRange name=\"{}\" sqref=\"{}\"", esc_attr(&r.title), sqref.join(" "));
        if let Some(h) = &r.password {
            s.push_str(&password_attrs(h, ""));
        }
        if let Some(sd) = &r.security_descriptor {
            let _ = write!(s, " securityDescriptor=\"{}\"", esc_attr(sd));
        }
        s.push_str("/>");
    }
    if s.is_empty() { s } else { format!("<protectedRanges>{s}</protectedRanges>") }
}

/// A note box's `<x:Anchor>` text and its width and height in points: the box read from the file
/// or [`DEFAULT_NOTE_BOX`], its corners moved with the note's `cell` and kept on the sheet.
fn note_anchor(cell: CellRef, b: Option<&NoteBox>) -> (String, (f64, f64)) {
    let b = b.unwrap_or(&DEFAULT_NOTE_BOX);
    let at = |base: u32, d: i64, max: u32| (i64::from(base) + d).clamp(0, i64::from(max) - 1);
    let corner = |k: &NoteCorner| format!("{}, {}, {}, {}", at(cell.col, k.col, MAX_COLS), k.col_px, at(cell.row, k.row, MAX_ROWS), k.row_px);
    (format!("{}, {}", corner(&b.from), corner(&b.to)), b.size_pt.unwrap_or(DEFAULT_NOTE_SIZE_PT))
}

/// Legacy VML shapes Excel uses to display notes (numbered from `base + 1`), followed by the
/// form control shapes `controls`. `idmap` lists the shape blocks the drawing uses.
pub(super) fn vml_xml(sheet: &Sheet, idmap: &str, base: u64, controls: &str) -> String {
    let mut s = format!(
        "<xml xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><o:shapelayout v:ext=\"edit\"><o:idmap v:ext=\"edit\" data=\"{idmap}\"/></o:shapelayout><v:shapetype id=\"_x0000_t202\" coordsize=\"21600,21600\" o:spt=\"202\" path=\"m,l,21600r21600,l21600,xe\"><v:stroke joinstyle=\"miter\"/><v:path gradientshapeok=\"t\" o:connecttype=\"rect\"/></v:shapetype>"
    );
    for (i, (cell, c)) in sheet.comments.iter().enumerate() {
        let id = base + 1 + i as u64;
        let vis = if c.visible { "visible" } else { "hidden" };
        let (anchor, (w, h)) = note_anchor(*cell, c.note_box.as_ref());
        let _ = write!(
            s,
            "<v:shape id=\"_x0000_s{id}\" type=\"#_x0000_t202\" style=\"position:absolute;margin-left:59.25pt;margin-top:1.5pt;width:{}pt;height:{}pt;z-index:{};visibility:{vis}\" fillcolor=\"#ffffe1\" o:insetmode=\"auto\"><v:fill color2=\"#ffffe1\"/><v:shadow on=\"t\" color=\"black\" obscured=\"t\"/><v:path o:connecttype=\"none\"/><v:textbox style=\"mso-direction-alt:auto\"><div style=\"text-align:left\"></div></v:textbox><x:ClientData ObjectType=\"Note\"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>{anchor}</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>{}</x:Row><x:Column>{}</x:Column>{}</x:ClientData></v:shape>",
            num(w),
            num(h),
            i + 1,
            cell.row,
            cell.col,
            if c.visible { "<x:Visible/>" } else { "" }
        );
    }
    s.push_str(controls);
    s.push_str("</xml>");
    s
}

#[cfg(test)]
mod tests {
    use gridcraft_model::TableColumn;

    use super::*;

    #[test]
    fn repeated_headers_are_renamed_without_retrying_suffixes() {
        let col = |n: &str| TableColumn {
            name: n.into(),
            totals: TotalsFn::None,
            totals_label: None,
            formula: None,
            query_field_id: None,
            unique_name: None,
            xml: None,
        };
        let mut columns: Vec<TableColumn> = (0..10_000).map(|_| col("Total")).collect();
        columns[1] = col("total3");
        let t = Table {
            id: 1,
            name: "T".into(),
            range: RangeRef::parse("A1:NTP2").unwrap(),
            header_row: true,
            totals_row: false,
            columns,
            style: String::new(),
            banded_rows: false,
            banded_cols: false,
            first_col: false,
            last_col: false,
            filter_button: false,
            filter: vec![],
            table_type: None,
            connection_id: None,
            query_table: None,
        };
        let names = table_columns(&t);
        assert_eq!(names.len(), 10_000);
        assert_eq!(&names[..4], ["Total", "total3", "Total2", "Total4"]);
        assert_eq!(names.iter().map(|n| n.to_lowercase()).collect::<HashSet<_>>().len(), 10_000);
    }
}
