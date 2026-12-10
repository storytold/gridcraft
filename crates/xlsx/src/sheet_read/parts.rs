use gridcraft_model::preserved::PreservedQueryTable;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;
use quick_xml::{NsReader, XmlVersion};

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
                query_field_id: None,
                query_source_id: None,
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
        sheet
            .comments
            .insert(cell, Comment { author, text, replies: vec![], threaded: false, resolved: false, visible: false, dates: vec![], note_box: None });
    }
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

/// The external data range's name (if any) in a complete SpreadsheetML query part. The
/// normal recovery reader can accept damaged markup, which must not be copied on save.
pub(crate) fn query_table_name(text: &str) -> Option<Option<String>> {
    let mut reader = NsReader::from_str(text);
    reader.config_mut().check_comments = true;
    let (mut root, mut depth, mut nodes) = (false, 0usize, 0usize);
    let mut name = None;
    let mut first = true;
    loop {
        let event = reader.read_event().ok()?;
        let open = matches!(&event, Event::Start(_));
        match event {
            Event::Start(e) | Event::Empty(e) => {
                let resolver = reader.resolver();
                let (ns, local) = resolver.resolve_element(e.name());
                if matches!(ns, ResolveResult::Unknown(_)) || depth >= xml::MAX_DEPTH || nodes >= xml::MAX_XML_NODES {
                    return None;
                }
                if depth == 0 {
                    if root || local.as_ref() != "queryTable" || !matches!(ns, ResolveResult::Bound(ns) if ns.as_ref() == NS_MAIN) {
                        return None;
                    }
                    root = true;
                }
                for attr in e.attributes() {
                    let attr = attr.ok()?;
                    if matches!(resolver.resolve_attribute(attr.key).0, ResolveResult::Unknown(_)) {
                        return None;
                    }
                    let value = attr.normalized_value(XmlVersion::Explicit1_0).ok()?;
                    if depth == 0 && attr.key.as_ref() == "name" {
                        name = Some(xml::decode_xstring(&value));
                    }
                }
                nodes += 1;
                depth += usize::from(open);
            }
            Event::End(_) => depth = depth.checked_sub(1)?,
            Event::Text(t) if depth != 0 || t.as_bytes().iter().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) => {}
            Event::Decl(d) if first => {
                d.version().ok()?;
                d.encoding().transpose().ok()?;
                d.standalone().transpose().ok()?;
            }
            Event::Comment(_) | Event::PI(_) => {}
            Event::CData(_) if depth != 0 => {}
            Event::GeneralRef(r) if depth != 0 => {
                if r.resolve_char_ref().ok()?.is_none() && !matches!(r.as_ref(), "amp" | "lt" | "gt" | "quot" | "apos") {
                    return None;
                }
            }
            Event::Eof => return (root && depth == 0).then_some(name),
            _ => return None,
        }
        first = false;
    }
}

/// Retains the original spelling and scopes of qualified attributes. The writer supplies
/// SpreadsheetML's default namespace itself, including when the source used a prefix for it.
pub(crate) fn read_query_table_attributes(bytes: &[u8], query: &mut PreservedQueryTable) {
    let text = xml::to_utf8(bytes);
    let mut reader = NsReader::from_reader(text.as_ref());
    let (mut depth, mut saw_filter, mut saw_columns, mut in_columns) = (0usize, false, false, false);
    let mut columns = query.columns.iter_mut();
    while let Ok(event) = reader.read_event() {
        let open = matches!(&event, Event::Start(_));
        match event {
            Event::Start(e) | Event::Empty(e) => {
                let resolver = reader.resolver();
                let (ns, local) = resolver.resolve_element(e.name());
                let local = if matches!(ns, ResolveResult::Bound(ns) if ns.as_ref() == NS_MAIN) { local.as_ref() } else { "" };
                let slot = match (depth, local) {
                    (0, "table") => Some(&mut query.attrs),
                    (0, _) => break,
                    (1, "autoFilter") if !saw_filter => {
                        saw_filter = true;
                        Some(&mut query.filter_attrs)
                    }
                    (1, "tableColumns") if !saw_columns => {
                        saw_columns = true;
                        in_columns = open;
                        Some(&mut query.columns_attrs)
                    }
                    (2, "tableColumn") if in_columns => columns.next().map(|c| &mut c.attrs),
                    _ => None,
                };
                if let Some(slot) = slot {
                    *slot = e
                        .attributes()
                        .flatten()
                        .filter_map(|a| {
                            a.key.prefix()?;
                            if matches!(resolver.resolve_attribute(a.key).0, ResolveResult::Unknown(_)) {
                                return None;
                            }
                            let value = a.normalized_value(XmlVersion::Explicit1_0).ok()?;
                            Some((a.key.as_ref().to_owned(), value.into_owned()))
                        })
                        .collect();
                }
                if depth >= xml::MAX_DEPTH || (depth == 0 && !open) {
                    break;
                }
                depth += usize::from(open);
            }
            Event::End(_) => {
                if depth <= 1 {
                    break;
                }
                in_columns &= depth != 2;
                depth -= 1;
            }
            Event::Eof => break,
            _ => {}
        }
    }
}

pub(super) fn read_threaded(cx: &Ctx<'_>, x: &El, sheet: &mut Sheet) {
    let mut by_id: HashMap<String, CellRef> = HashMap::new();
    let mut replies: Vec<(String, String, String, String)> = vec![];
    for t in x.kids("threadedComment") {
        let Some(cell) = t.attr("ref").and_then(CellRef::parse) else { continue };
        let author = t.attr("personId").and_then(|p| cx.persons.get(p)).cloned().unwrap_or_default();
        let text = t.child("text").map(|e| e.text.clone()).unwrap_or_default();
        let date = t.attr("dT").unwrap_or("").to_string();
        match t.attr("parentId") {
            Some(p) => replies.push((p.to_string(), author, text, date)),
            None => {
                if let Some(id) = t.attr("id") {
                    by_id.insert(id.to_string(), cell);
                }
                let dates = if date.is_empty() { vec![] } else { vec![date] };
                sheet.comments.insert(
                    cell,
                    Comment { author, text, replies: vec![], threaded: true, resolved: t.flag("done", false), visible: false, dates, note_box: None },
                );
            }
        }
    }
    // Replies in file order; ones whose thread is missing are dropped.
    for (parent, author, text, date) in replies {
        if let Some(c) = by_id.get(&parent)
            && let Some(cm) = sheet.comments.get_mut(c)
        {
            if !date.is_empty() {
                // `dates[0]` is the thread, `dates[i + 1]` reply i; unknown dates stay empty.
                let at = cm.replies.len() + 1;
                if cm.dates.len() < at {
                    cm.dates.resize(at, String::new());
                }
                cm.dates.push(date);
            }
            cm.replies.push((author, text));
        }
    }
}
