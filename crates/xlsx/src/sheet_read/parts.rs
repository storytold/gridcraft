use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use gridcraft_model::CommentThread;
use gridcraft_model::preserved::PreservedNoteText;
use quick_xml::Reader;
use quick_xml::events::Event;

use super::{
    AutoFilter, CellRef, Comment, Ctx, El, FilterCriterion, HashMap, MAX_COLS, MAX_ROWS, NoteBox, NoteCorner, RangeRef, Sheet, Table, TableColumn,
    TotalsFn, XmlColumnPr, from_file, xml,
};
use crate::write::NS_MAIN;

/// `rels` maps relationship ids to relationships (the first of duplicate ids). `budget` counts the
/// cells and bytes this sheet's hyperlinks have copied so far, across `<hyperlinks>` blocks.
pub(super) fn from_craft_table(cx: &mut Ctx<'_>, t: &craft_xlsx::Table) -> Table {
    let columns = t
        .columns
        .iter()
        .map(|c| {
            let totals = match c.totals_row_function.as_deref().unwrap_or("none") {
                "average" => TotalsFn::Average,
                "count" => TotalsFn::Count,
                "countNums" => TotalsFn::CountNums,
                "max" => TotalsFn::Max,
                "min" => TotalsFn::Min,
                "sum" => TotalsFn::Sum,
                "stdDev" => TotalsFn::StdDev,
                "var" => TotalsFn::Var,
                "custom" => TotalsFn::Custom,
                _ => TotalsFn::None,
            };
            let totals_label =
                if totals == TotalsFn::Custom { c.totals_row_formula.as_ref().map(|(f, _)| from_file(f.trim())) } else { c.totals_row_label.clone() };
            let xml = c.other.iter().find(|e| e.name == "xmlColumnPr").and_then(|x| {
                Some(XmlColumnPr {
                    map_id: x.attr_u32("mapId")?,
                    xpath: x.attr("xpath")?.to_string(),
                    data_type: x.attr("xmlDataType").unwrap_or("string").to_string(),
                    denormalized: x.flag("denormalized", false),
                })
            });
            TableColumn {
                name: xml::decode_xstring(c.name.as_deref().unwrap_or("")),
                totals,
                totals_label,
                formula: c.calculated_formula.as_ref().map(|(f, _)| from_file(f.trim())),
                unique_name: c.unique_name.clone(),
                query_field_id: c.query_table_field_id,
                xml,
            }
        })
        .collect();
    let xml_table = t.table_type.as_deref() == Some("xml");
    let si = t.style.as_ref();
    let filter = t.auto_filter.as_ref().and_then(|af| read_autofilter(cx, &super::from_craft_el(af))).map(|af| af.criteria).unwrap_or_default();
    Table {
        id: t.id.unwrap_or(0),
        name: t.display_name.as_deref().or(t.name.as_deref()).unwrap_or("Table").to_string(),
        range: super::to_range_ref(t.range),
        header_row: t.header_row_count.unwrap_or(1) > 0,
        totals_row: t.totals_row_count.unwrap_or(0) > 0,
        columns,
        style: si.and_then(|s| s.name.as_deref()).unwrap_or("").to_string(),
        banded_rows: si.is_some_and(|s| s.show_row_stripes.unwrap_or(false)),
        banded_cols: si.is_some_and(|s| s.show_column_stripes.unwrap_or(false)),
        first_col: si.is_some_and(|s| s.show_first_column.unwrap_or(false)),
        last_col: si.is_some_and(|s| s.show_last_column.unwrap_or(false)),
        filter_button: t.auto_filter.is_some(),
        filter,
        table_type: xml_table.then(|| "xml".to_string()),
        connection_id: t.connection_id.filter(|_| xml_table),
        query_table: None,
    }
}

/// Some writers name a table part's columns `Column1`, `Column2`, … by position while the header
/// cells carry the real names, which the formulas use. Such a column takes its header's text, so
/// that saving doesn't write the placeholder over it. When that would repeat a name (compared
/// without case), the table stays as read.
pub(super) fn name_placeholder_columns(sheet: &Sheet, t: &mut Table) {
    if !t.header_row {
        return;
    }
    let mut taken = HashSet::new();
    let mut names = Vec::new();
    for (i, (column, col)) in t.columns.iter().zip(t.range.start.col..=t.range.end.col).enumerate() {
        let header = (column.name == format!("Column{}", i + 1))
            .then(|| sheet.value(CellRef::new(t.range.start.row, col)).to_text().ok())
            .flatten()
            .filter(|text| !text.trim().is_empty());
        let name = header.unwrap_or_else(|| column.name.clone());
        if !taken.insert(name.to_lowercase()) {
            return;
        }
        names.push(name);
    }
    for (column, name) in t.columns.iter_mut().zip(names) {
        column.name = name;
    }
}

pub(super) fn apply_craft_comments(comments: &craft_xlsx::Comments, sheet: &mut Sheet) {
    for c in &comments.comments {
        let cell = CellRef::new(c.at.row, c.at.col);
        let author = comments.author(c).unwrap_or("").to_string();
        let mut text = c.text.text.to_string();
        if !author.is_empty()
            && let Some(rest) = text.strip_prefix(&format!("{author}:"))
        {
            text = rest.strip_prefix('\n').unwrap_or(rest).to_string();
        }
        let preserved_note_text = preserve_note_text(&c.text, &author, &text);
        sheet.comments.insert(
            cell,
            Comment {
                uid: Default::default(),
                author,
                text,
                replies: vec![],
                other_threads: vec![],
                threaded: false,
                resolved: false,
                visible: false,
                dates: vec![],
                note_box: None,
                preserved_note_text,
            },
        );
    }
}

fn preserve_note_text(item: &craft_xlsx::StringItem, author: &str, text: &str) -> Option<Arc<PreservedNoteText>> {
    if !item.runs.iter().any(|run| run.font.is_some()) {
        return None;
    }
    let mut element = item.to_el("text");
    // Keep the base text and run formatting. Phonetic properties can refer to source font IDs.
    element.children.retain(|node| matches!(node, craft_xml::Node::El(el) if matches!(el.name.as_str(), "t" | "r")));
    // If an input mixes direct text with runs, the codec may emit only the runs.
    if craft_xlsx::rich_text(&element) != item.text.as_ref() {
        return None;
    }
    Some(Arc::new(PreservedNoteText { author: author.to_owned(), text: text.to_owned(), xml: element.to_xml() }))
}

pub(super) fn apply_craft_note_shapes(shapes: &[craft_xlsx::NoteShape], sheet: &mut Sheet) {
    for s in shapes {
        let cell = CellRef::new(s.at.row, s.at.col);
        let Some(c) = sheet.comments.get_mut(&cell) else { continue };
        if s.visible && !c.threaded {
            c.visible = true;
        }
        if let Some([c1, dx1, r1, dy1, c2, dx2, r2, dy2]) = s.anchor
            && c1.max(c2) < MAX_COLS
            && r1.max(r2) < MAX_ROWS
        {
            let corner = |col: u32, col_px: u32, row: u32, row_px: u32| NoteCorner {
                col: i64::from(col) - i64::from(cell.col),
                col_px,
                row: i64::from(row) - i64::from(cell.row),
                row_px,
            };
            let nb = NoteBox { from: corner(c1, dx1, r1, dy1), to: corner(c2, dx2, r2, dy2), size_pt: s.size_pt };
            c.note_box = (nb != crate::sheet_write::DEFAULT_NOTE_BOX).then_some(nb);
        }
    }
}

fn filter_op(s: Option<&str>) -> &'static str {
    match s.unwrap_or("equal") {
        "lessThan" => "<",
        "lessThanOrEqual" => "<=",
        "notEqual" => "<>",
        "greaterThanOrEqual" => ">=",
        "greaterThan" => ">",
        _ => "=",
    }
}

const GC_FILTER_EXT_URI: &str = "{D7C4E9A1-2943-4B8E-9A11-6F8B2C4D5E01}";

/// Parses an `<autoFilter>` element into model criteria, restoring any GridCraft checklist identity extension.
pub fn read_autofilter(cx: &mut Ctx<'_>, e: &El) -> Option<AutoFilter> {
    let range = e.attr("ref").and_then(RangeRef::parse)?;
    let mut ext_identities: HashMap<u32, Vec<String>> = HashMap::new();
    for col_el in e
        .kids("extLst")
        .flat_map(|ext_lst| ext_lst.kids("ext"))
        .filter(|ext| ext.attr("uri") == Some(GC_FILTER_EXT_URI))
        .filter_map(|ext| ext.child("identities"))
        .flat_map(|ids| ids.kids("col"))
    {
        if let Some(col_id) = col_el.attr_u32("colId") {
            let ids: Vec<String> = col_el.kids("i").filter_map(|item| item.attr("v")).map(str::to_string).collect();
            if !ids.is_empty() {
                ext_identities.insert(col_id, ids);
            }
        }
    }
    let mut criteria = vec![];
    for fc in e.kids("filterColumn") {
        let Some(col) = fc.attr_u32("colId") else { continue };
        let crit = if let Some(f) = fc.child("filters") {
            FilterCriterion::Values {
                values: f.kids("filter").filter_map(|x| x.attr("val")).map(str::to_string).collect(),
                blanks: f.flag("blank", false),
                identities: ext_identities.remove(&col).unwrap_or_default(),
            }
        } else if let Some(cf) = fc.child("customFilters") {
            let mut it = cf.kids("customFilter").map(|c| (filter_op(c.attr("operator")).to_string(), c.attr("val").unwrap_or("").to_string()));
            let Some(a) = it.next() else { continue };
            FilterCriterion::Custom { a, b: it.next(), and: cf.flag("and", false) }
        } else if let Some(t) = fc.child("top10") {
            FilterCriterion::Top10 {
                bottom: !t.flag("top", true),
                percent: t.flag("percent", false),
                count: t.attr_f64("val").unwrap_or(10.0).clamp(0.0, 1e9) as u32,
            }
        } else if let Some(d) = fc.child("dynamicFilter") {
            match d.attr("type") {
                Some("aboveAverage") => FilterCriterion::AboveAverage(true),
                Some("belowAverage") => FilterCriterion::AboveAverage(false),
                _ => {
                    cx.warn("date filters in AutoFilters are not supported");
                    continue;
                }
            }
        } else if let Some(c) = fc.child("colorFilter") {
            let Some(dxf) = c.attr_u32("dxfId").and_then(|i| cx.dxfs.get(i as usize)) else { continue };
            if c.flag("cellColor", true) { FilterCriterion::FillColor(dxf.fill.fg) } else { FilterCriterion::FontColor(dxf.font.color) }
        } else if let Some(i) = fc.child("iconFilter") {
            let Some(set) = i.attr("iconSet") else { continue };
            FilterCriterion::Icon { set: set.to_string(), id: i.attr_u32("iconId") }
        } else {
            continue;
        };
        criteria.push((col, crit));
    }
    Some(AutoFilter { range, criteria })
}

/// Most bytes kept for one table's query table part.
const MAX_QUERY_TABLE: u64 = 1024 * 1024;

/// Keeps the query table part a table of type `queryTable` points to. Without the part the table
/// is written as a plain table, so a file that names none stays valid.
pub(super) fn read_query_table(cx: &mut Ctx<'_>, part: &str, source: &craft_xlsx::Table, t: &mut Table) {
    if source.table_type.as_deref() != Some("queryTable") {
        return;
    }
    let target = match cx.pkg.rels(part) {
        Ok(rels) => rels.into_iter().find(|r| r.kind == "queryTable" && !r.external).map(|r| r.target),
        Err(_) => None,
    };
    let kept = target.and_then(|n| {
        let bytes = cx.pkg.read_limited(&n, MAX_QUERY_TABLE).ok().flatten()?;
        // Its own relationships (none in practice) would need to be kept with it.
        let own_rels = cx.pkg.rels(&n).ok().is_none_or(|r| !r.is_empty());
        let text = String::from_utf8(bytes).ok()?;
        (!own_rels && xml::parse(text.as_bytes()).is_ok() && is_query_table_root(&text)).then_some(text)
    });
    match kept {
        Some(text) => {
            t.query_table = Some(text);
            t.table_type = Some("queryTable".to_string());
            t.connection_id = source.connection_id;
        }
        None => cx.warn(format!("table \"{}\": its query table could not be kept; the table was kept as a plain table", t.name)),
    }
}

/// Whether a part's root is `queryTable` in the SpreadsheetML namespace. `El` drops namespaces, so
/// this reads the root start tag itself, for a default or a prefixed namespace binding.
fn is_query_table_root(text: &str) -> bool {
    let mut reader = Reader::from_reader(text.as_bytes());
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e) | Event::Empty(e)) => {
                let raw = e.name();
                let raw = raw.as_ref();
                let (prefix, local) = raw.split_once(':').unwrap_or(("", raw));
                return local == "queryTable"
                    && e.attributes().flatten().any(|a| {
                        let key = a.key.as_ref();
                        let bound = if prefix.is_empty() { key == "xmlns" } else { key.strip_prefix("xmlns:") == Some(prefix) };
                        bound && a.value.as_ref() == NS_MAIN
                    });
            }
            Ok(Event::Decl(_) | Event::Comment(_) | Event::PI(_) | Event::DocType(_)) => {}
            Ok(Event::Text(t)) if t.as_bytes().iter().all(u8::is_ascii_whitespace) => {}
            _ => return false,
        }
        buf.clear();
    }
}

pub(super) fn read_threaded(cx: &Ctx<'_>, x: &El, sheet: &mut Sheet) {
    let mut by_id = HashMap::new();
    let mut threads: BTreeMap<CellRef, Vec<CommentThread>> = BTreeMap::new();
    let mut replies = Vec::new();
    for t in x.kids("threadedComment") {
        let cell = match t.attr("ref") {
            Some(reference) => match CellRef::parse(reference) {
                Some(cell) => Some(cell),
                None => continue,
            },
            None => None,
        };
        let author = t.attr("personId").and_then(|p| cx.persons.get(p)).cloned().unwrap_or_default();
        let text = t.child("text").map(|e| e.text.clone()).unwrap_or_default();
        let date = t.attr("dT").unwrap_or("").to_string();
        match t.attr("parentId") {
            Some(parent) => replies.push((parent, cell, author, text, date)),
            None => {
                let Some(cell) = cell else { continue };
                let roots = threads.entry(cell).or_default();
                if let Some(id) = t.attr("id").filter(|id| !id.is_empty()) {
                    by_id.entry(id).and_modify(|root| *root = None).or_insert(Some((cell, roots.len())));
                }
                let dates = if date.is_empty() { vec![] } else { vec![date] };
                roots.push(CommentThread { uid: Default::default(), author, text, replies: vec![], resolved: t.flag("done", false), dates });
            }
        }
    }
    // Replies can precede their root. An omitted reference inherits the parent's cell.
    for (parent, cell, author, text, date) in replies {
        if let Some(Some((root_cell, index))) = by_id.get(parent)
            && cell.is_none_or(|cell| cell == *root_cell)
            && let Some(thread) = threads.get_mut(root_cell).and_then(|roots| roots.get_mut(*index))
        {
            if !date.is_empty() {
                // `dates[0]` is the thread, `dates[i + 1]` reply i; unknown dates stay empty.
                let at = thread.replies.len() + 1;
                if thread.dates.len() < at {
                    thread.dates.resize(at, String::new());
                }
                thread.dates.push(date);
            }
            thread.replies.push((author, text));
        }
    }
    for (cell, mut other_threads) in threads {
        let Some(primary) = other_threads.pop() else { continue };
        if let Some(previous) = sheet.comments.remove(&cell).filter(|comment| comment.threaded) {
            let mut earlier = previous.other_threads;
            earlier.push(CommentThread {
                uid: previous.uid,
                author: previous.author,
                text: previous.text,
                replies: previous.replies,
                resolved: previous.resolved,
                dates: previous.dates,
            });
            earlier.append(&mut other_threads);
            other_threads = earlier;
        }
        sheet.comments.insert(
            cell,
            Comment {
                uid: primary.uid,
                author: primary.author,
                text: primary.text,
                replies: primary.replies,
                other_threads,
                threaded: true,
                resolved: primary.resolved,
                visible: false,
                dates: primary.dates,
                note_box: None,
                preserved_note_text: None,
            },
        );
    }
}
