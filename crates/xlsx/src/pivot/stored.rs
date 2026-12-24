//! Where a stored PivotTable report shows its values: which items each of its rows and columns
//! stands for, as the file says it. `<rowItems>` and `<colItems>` (ECMA-376 Part 1 §18.10.1.84 and
//! §18.10.1.14) list them for each row and column of the report's data area.
//!
//! The writer doesn't write those lists, so a report whose layout came from a file is saved with a
//! GridCraft extension ([`EXT_GC_REPORT`]) that says the same, in terms of field names and values.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::Range;

use quick_xml::events::{BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};

use super::read::{FieldIn, item_label_el, item_value_el};
use super::write::item_xml;
use super::{
    CellRef, DateSystem, EXT_GC_REPORT, El, KeptPivot, NS_GC, PivotDataCell, PivotFunc, PivotItemRef, PivotTable, RangeRef, Sheet, Value,
    default_caption, esc_attr, func_from, label,
};

/// Most value cells of a report indexed, the engine's own limit for a report.
const MAX_CELLS: usize = 1_000_000;

/// Most memory for those cells of all the reports of a workbook, and for the lines they are on. A
/// file can repeat long items with little text (an `r` attribute stands for the line above), so its
/// own size doesn't bound them. A report past it is read as one the file doesn't describe.
pub(crate) const MAX_BYTES: usize = 256 << 20;

/// Takes the memory of a line or cell with these items (field and label) and names from what is
/// `left`, before they are copied; `None` when it is more. (An item's value shares its text with
/// the file's list of them.)
fn take<'a>(left: &mut usize, items: impl IntoIterator<Item = (&'a str, &'a str)>, names: &[&str]) -> Option<()> {
    let size = |(field, label): (&str, &str)| size_of::<PivotItemRef>().saturating_add(field.len()).saturating_add(label.len());
    let bytes = names.iter().fold(size_of::<PivotDataCell>(), |n, name| n.saturating_add(name.len()));
    let bytes = items.into_iter().fold(bytes, |n, it| n.saturating_add(size(it)));
    let rest = left.checked_sub(bytes);
    *left = rest.unwrap_or(0);
    rest.map(|_| ())
}

/// An item's texts, for [`take`].
fn texts(it: &PivotItemRef) -> (&str, &str) {
    (&it.field, &it.label)
}

/// A row or column of the report's data area.
#[derive(Clone, Debug, Default, PartialEq)]
struct Line {
    /// Its row or column on the report, from the top-left cell of the report without its filters
    /// (the file says where that is; blank rows between it and the filters are the user's).
    at: u32,
    items: Vec<PivotItemRef>,
    /// The caption of the value field it shows, when Σ Values is on its axis.
    data: Option<String>,
}

/// The value cells of the report at `report` (with its filters; `body` without them) as the file
/// describes it. `None` when the file doesn't, or not for this report's size, or it groups items:
/// the index is then built from the source. `left` is what [`MAX_BYTES`] has left.
pub(super) fn read(
    x: &El,
    fields: &[FieldIn],
    body: RangeRef,
    report: RangeRef,
    sheet: &Sheet,
    sys: DateSystem,
    left: &mut usize,
) -> Option<Vec<PivotDataCell>> {
    let data: Vec<(String, &str)> = x
        .child("dataFields")?
        .kids("dataField")
        .map(|d| {
            let source = fields.get(d.attr_u32("fld")? as usize)?.name.as_str();
            let func = d.attr("subtotal").and_then(func_from).unwrap_or(PivotFunc::Sum);
            let named = d.attr("name");
            take(left, [], &[named.unwrap_or(source)])?;
            Some((named.map_or_else(|| default_caption(func, source), str::to_string), source))
        })
        .collect::<Option<_>>()?;
    let (rows, cols) = match kept_lines(x, sys, left) {
        Some(lines) => lines,
        None => {
            let loc = x.child("location")?;
            let first_row = loc.attr_u32("firstDataRow")?;
            let first_col = loc.attr_u32("firstDataCol")?;
            let height = body.height().checked_sub(first_row)?;
            let width = body.width().checked_sub(first_col)?;
            let captions: Vec<&str> = data.iter().map(|d| d.0.as_str()).collect();
            let rows = axis_lines(x, fields, &captions, ["rowFields", "rowItems"], first_row..first_row.checked_add(height)?, left)?;
            (rows, axis_lines(x, fields, &captions, ["colFields", "colItems"], first_col..first_col.checked_add(width)?, left)?)
        }
    };
    if rows.len().checked_mul(cols.len())? > MAX_CELLS {
        return None;
    }
    let above = body.start.row.checked_sub(report.start.row)?;
    let mut by_caption = HashMap::new();
    for d in &data {
        by_caption.entry(d.0.as_str()).or_insert(d);
    }
    let mut cells = Vec::new();
    for row in &rows {
        for col in &cols {
            let at = CellRef::new(body.start.row.checked_add(row.at)?, body.start.col.checked_add(col.at)?);
            // An empty cell has no value to find: no records, or a group's row without a subtotal.
            if !body.contains(at) || sheet.value(at).is_empty() {
                continue;
            }
            let field = match (row.data.as_ref().or(col.data.as_ref()), data.as_slice()) {
                (Some(name), _) => by_caption.get(name.as_str()).copied(),
                (None, [one]) => Some(one),
                (None, _) => None,
            };
            let Some((caption, source)) = field else { continue };
            take(left, row.items.iter().chain(&col.items).map(texts), &[caption, source])?;
            cells.push(PivotDataCell {
                data_field: caption.clone(),
                source_col: (*source).to_string(),
                items: row.items.iter().chain(&col.items).cloned().collect(),
                row: row.at.checked_add(above)?,
                col: col.at,
            });
        }
    }
    (!cells.is_empty()).then_some(cells)
}

/// The lines of an axis from its fields and its `<rowItems>` or `<colItems>` (`tags`), which must
/// have one for each of `lines`.
fn axis_lines(x: &El, fields: &[FieldIn], data: &[&str], tags: [&str; 2], lines: Range<u32>, left: &mut usize) -> Option<Vec<Line>> {
    let [fields_tag, items_tag] = tags;
    let axis: Vec<i64> = x.child(fields_tag).map(|e| e.kids("field").map(|f| f.attr_i64("x")).collect::<Option<_>>()).unwrap_or(Some(vec![]))?;
    let has_values = axis.contains(&-2);
    // An axis shows a field once. One listed again and again would copy its items each time.
    let mut seen = HashSet::new();
    if !axis.iter().all(|i| seen.insert(*i)) {
        return None;
    }
    let pivot_fields: Vec<&El> = x.child("pivotFields").map(|e| e.kids("pivotField").collect()).unwrap_or_default();
    // Each level's items as `<items>` lists them; `None` for Σ Values.
    let levels: Vec<Option<(&FieldIn, Vec<&El>)>> = axis
        .iter()
        .map(|&i| {
            if i == -2 {
                return Some(None);
            }
            let i = usize::try_from(i).ok()?;
            let field = fields.get(i).filter(|f| f.group.is_none())?;
            let listed = pivot_fields.get(i)?.child("items")?.kids("item").collect();
            Some(Some((field, listed)))
        })
        .collect::<Option<_>>()?;
    let listed: Vec<&El> = x.child(items_tag)?.kids("i").collect();
    if listed.len() != lines.len() {
        return None;
    }
    let mut out = Vec::new();
    // The items of the line above, whose first `r` a line repeats.
    let mut path: Vec<usize> = Vec::new();
    for (at, line) in lines.zip(listed) {
        path.truncate(line.attr_u32("r").unwrap_or(0) as usize);
        path.extend(line.kids("x").map(|x| x.attr_u32("v").unwrap_or(0) as usize));
        let items: Option<Vec<(&FieldIn, &String, &Value)>> = match line.attr("t").unwrap_or("data") {
            "grand" => Some(vec![]),
            "data" | "default" => path
                .iter()
                .zip(&levels)
                .filter_map(|(v, level)| {
                    let (field, listed) = level.as_ref()?;
                    let item = listed.get(*v).and_then(|it| it.attr_u32("x")).map(|x| x as usize);
                    Some(item.and_then(|k| Some((*field, field.labels().get(k)?, field.values.get(k)?))))
                })
                .collect(),
            // A blank line, or a subtotal by a function of its own.
            _ => None,
        };
        if let Some(items) = items {
            let name = if has_values { Some(*data.get(line.attr_u32("i").unwrap_or(0) as usize)?) } else { None };
            take(left, items.iter().map(|(field, label, _)| (field.name.as_str(), label.as_str())), &[name.unwrap_or_default()])?;
            let items = items
                .into_iter()
                .map(|(field, label, value)| PivotItemRef { field: field.name.clone(), label: label.clone(), value: value.clone() })
                .collect();
            out.push(Line { at, items, data: name.map(str::to_string) });
        }
    }
    Some(out)
}

/// How many rows a file has a report's filters start above it, when it doesn't say: one for each of
/// its `pages` and a blank one.
pub(super) fn usual_above(pages: usize) -> u32 {
    if pages == 0 { 0 } else { u32::try_from(pages).unwrap_or(u32::MAX).saturating_add(1) }
}

/// What [`ext`] wrote.
fn kept(x: &El) -> Option<&El> {
    x.child("extLst")?.kids("ext").find(|e| e.attr("uri") == Some(EXT_GC_REPORT))?.child("report")
}

/// How many rows the report's filters start above it, when [`ext`] says it.
pub(super) fn kept_above(x: &El) -> Option<u32> {
    kept(x)?.attr_u32("above")
}

/// The lines [`ext`] wrote. Each is as long as the file has it, so its memory is taken once it is read.
fn kept_lines(x: &El, sys: DateSystem, left: &mut usize) -> Option<(Vec<Line>, Vec<Line>)> {
    let report = kept(x)?;
    let mut lines = |tag: &str| -> Option<Vec<Line>> {
        report
            .kids(tag)
            .map(|l| {
                let items = l
                    .kids("item")
                    .map(|it| {
                        let v = it.children.first()?;
                        let label = it.attr("label").map_or_else(|| item_label_el(v, sys), str::to_string);
                        Some(PivotItemRef { field: it.attr("field")?.to_string(), label, value: item_value_el(v, sys) })
                    })
                    .collect::<Option<Vec<_>>>()?;
                let data = l.attr("data");
                take(left, items.iter().map(texts), &[data.unwrap_or_default()])?;
                Some(Line { at: l.attr_u32("at")?, items, data: data.map(str::to_string) })
            })
            .collect()
    };
    Some((lines("row")?, lines("col")?))
}

/// The extension that keeps what a file can't say of the report: how many rows its filters start above
/// it, unless they are the `usual` ones, and where a report as a file stored it shows its values (the
/// index of any other is built from the source). Empty without either.
pub(super) fn ext(pt: &PivotTable, usual: Option<u32>) -> String {
    let above = pt.last_range.map(|r| pt.anchor.row.saturating_sub(r.start.row)).filter(|n| Some(*n) != usual);
    let lines = lines_xml(pt);
    if lines.is_empty() && above.is_none() {
        return String::new();
    }
    let above = above.map(|n| format!(" above=\"{n}\"")).unwrap_or_default();
    format!("<ext uri=\"{EXT_GC_REPORT}\" xmlns:gc=\"{NS_GC}\"><gc:report{above}>{lines}</gc:report></ext>")
}

/// The lines of a report as a file stored it.
fn lines_xml(pt: &PivotTable) -> String {
    let Some(cells) = pt.data_index.cells().filter(|_| pt.stored_report) else { return String::new() };
    let on_rows = |field: &str| pt.rows.iter().any(|f| f.source_col == field);
    // The lines by position. A line shows one value field when Σ Values is on its axis, or when
    // there is only one.
    let mut axes = [BTreeMap::new(), BTreeMap::new()];
    // Lines name their value field by its caption, not by its place among the fields: a field that
    // no longer has a source isn't written. Captions that aren't unique are written changed.
    let mut names = HashSet::new();
    if !pt.values.iter().all(|v| names.insert(v.name.to_lowercase())) {
        return String::new();
    }
    let above = pt.last_range.map_or(0, |r| pt.anchor.row.saturating_sub(r.start.row));
    for c in cells {
        let data = c.data_field.as_str();
        let Some(row) = c.row.checked_sub(above).filter(|_| names.contains(&data.to_lowercase())) else { return String::new() };
        for (axis, at, rows) in axes.iter_mut().zip([(row, true), (c.col, false)]).map(|(axis, (at, rows))| (axis, at, rows)) {
            let items: Vec<&PivotItemRef> = c.items.iter().filter(|it| on_rows(&it.field) == rows).collect();
            let line = axis.entry(at).or_insert_with(|| (items.clone(), Some(data)));
            // Every cell of a line has its items, or the lines don't say what this one is.
            if line.0 != items {
                return String::new();
            }
            if line.1 != Some(data) {
                line.1 = None;
            }
        }
    }
    let mut s = String::new();
    for (axis, tag) in axes.iter().zip(["row", "col"]) {
        for (at, (items, data)) in axis {
            let _ = write!(s, "<gc:{tag} at=\"{at}\"");
            if let Some(d) = data {
                let _ = write!(s, " data=\"{}\"", esc_attr(d));
            }
            s.push('>');
            for it in items {
                // The item's value, as a cache writes it, and the label it shows when that isn't the
                // value's own (a number in a format): a number is found by its value first.
                let xml = item_xml(&it.value, DateSystem::D1900, false).replacen('<', "<gc:", 1);
                let _ = write!(s, "<gc:item field=\"{}\"", esc_attr(&it.field));
                if label(&it.value) != it.label {
                    let _ = write!(s, " label=\"{}\"", esc_attr(&it.label));
                }
                let _ = write!(s, ">{xml}</gc:item>");
            }
            let _ = write!(s, "</gc:{tag}>");
        }
    }
    s
}

/// The part of a kept PivotTable whose cells inserted or deleted rows or columns moved: the file's
/// own (`data`) with its new place, and with the extension that says where its values are now. Its
/// `<rowItems>` and `<colItems>` don't know of rows added inside the report. `None` when the report
/// was deleted.
pub(crate) fn moved_part(k: &KeptPivot, data: &[u8]) -> Option<Vec<u8>> {
    let pt = &k.report;
    let end = pt.last_range?.end;
    let place = RangeRef::new(pt.anchor, CellRef::new(end.row.max(pt.anchor.row), end.col.max(pt.anchor.col)));
    // Written also without lines: the reader finds no values then, rather than those of the old place.
    let report = ext(pt, None);
    let text = crate::xml::to_utf8(data);
    let mut reader = Reader::from_reader(text.as_ref());
    let mut writer = Writer::new(Vec::with_capacity(data.len().saturating_add(report.len())));
    let mut buf = vec![];
    // How many elements are open, and of those skipped (an earlier extension of ours).
    let (mut depth, mut skipped) = (0usize, 0usize);
    let mut placed = false;
    loop {
        let ev = reader.read_event_into(&mut buf).ok()?;
        if skipped > 0 {
            match ev {
                Event::Eof => return None,
                Event::Start(_) => skipped += 1,
                Event::End(_) => skipped -= 1,
                _ => {}
            }
            buf.clear();
            continue;
        }
        match ev {
            Event::Eof => break,
            Event::Start(e) => {
                if depth == 2 && is_ours(&e) {
                    skipped = 1;
                } else {
                    let e = if depth == 1 { at_place(e.into_owned(), place)? } else { e.into_owned() };
                    writer.write_event(Event::Start(e)).ok()?;
                    depth += 1;
                }
            }
            Event::Empty(e) => {
                if depth == 1 && e.local_name().as_ref() == "extLst" {
                    // Written with the extension below.
                } else if !(depth == 2 && is_ours(&e)) {
                    let e = if depth == 1 { at_place(e.into_owned(), place)? } else { e.into_owned() };
                    writer.write_event(Event::Empty(e)).ok()?;
                }
            }
            Event::End(e) => {
                let name = e.name().as_ref().to_owned();
                let prefix = name.split_once(':').map(|(p, _)| format!("{p}:")).unwrap_or_default();
                let ours = report.replacen("<ext ", &format!("<{prefix}ext "), 1).replace("</ext>", &format!("</{prefix}ext>"));
                if !placed && depth == 2 && e.local_name().as_ref() == "extLst" {
                    writer.write_event(Event::Text(BytesText::from_escaped(ours))).ok()?;
                    placed = true;
                } else if !placed && depth == 1 {
                    let list = format!("<{prefix}extLst>{ours}</{prefix}extLst>");
                    writer.write_event(Event::Text(BytesText::from_escaped(list))).ok()?;
                    placed = true;
                }
                writer.write_event(Event::End(e)).ok()?;
                depth = depth.checked_sub(1)?;
            }
            ev => writer.write_event(crate::xml::as_utf8(ev)).ok()?,
        }
        buf.clear();
    }
    placed.then(|| writer.into_inner())
}

/// Whether an `<ext>` is the one [`ext`] writes.
fn is_ours(e: &BytesStart<'_>) -> bool {
    e.local_name().as_ref() == "ext" && e.attributes().with_checks(false).flatten().any(|a| a.key.as_ref() == "uri" && *a.value == *EXT_GC_REPORT)
}

/// A child of `<pivotTableDefinition>`; `<location>` with the report's place.
fn at_place(e: BytesStart<'static>, place: RangeRef) -> Option<BytesStart<'static>> {
    if e.local_name().as_ref() != "location" {
        return Some(e);
    }
    let mut out = BytesStart::new(e.name().as_ref().to_owned());
    for a in e.attributes().with_checks(false) {
        let mut a = a.ok()?;
        if a.key.as_ref() == "ref" {
            a.value = place.a1().into();
        }
        out.push_attribute(a);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_not_kept_past_the_memory_left_for_them() {
        let xml = format!(
            r#"<pivotTableDefinition><extLst><ext uri="{EXT_GC_REPORT}"><report><row at="1" data="Sum"><item field="Region"><s v="North"/></item></row><col at="1"/></report></ext></extLst></pivotTableDefinition>"#
        );
        let x = crate::xml::parse(xml.as_bytes()).unwrap();
        let mut left = MAX_BYTES;
        let (rows, cols) = kept_lines(&x, DateSystem::D1900, &mut left).unwrap();
        assert_eq!((rows.len(), cols.len(), rows[0].items[0].label.as_str()), (1, 1, "North"));
        let used = MAX_BYTES - left;
        assert!(used > 0);
        assert!(kept_lines(&x, DateSystem::D1900, &mut { used }).is_some());
        assert!(kept_lines(&x, DateSystem::D1900, &mut { used - 1 }).is_none());
    }

    #[test]
    fn captions_are_not_copied_past_the_memory_left_for_them() {
        let source = "x".repeat(1000);
        let xml = format!(
            r#"<pivotTableDefinition><location ref="A1:B2" firstDataRow="1" firstDataCol="1"/><dataFields>{}</dataFields></pivotTableDefinition>"#,
            r#"<dataField fld="0"/>"#.repeat(10)
        );
        let x = crate::xml::parse(xml.as_bytes()).unwrap();
        let mut field = FieldIn::default();
        field.name = source;
        let fields = [field];
        let report = RangeRef::parse("A1:B2").unwrap();
        let mut left = 5000;
        assert!(read(&x, &fields, report, report, &Sheet::new("S"), DateSystem::D1900, &mut left).is_none());
        assert_eq!(left, 0, "it stopped at the limit");
    }
}
