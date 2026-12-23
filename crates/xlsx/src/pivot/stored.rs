//! Where a stored PivotTable report shows its values: which items each of its rows and columns
//! stands for, as the file says it. `<rowItems>` and `<colItems>` (ECMA-376 Part 1 §18.10.1.84 and
//! §18.10.1.14) list them for each row and column of the report's data area.
//!
//! The writer doesn't write those lists, so a report whose layout came from a file is saved with a
//! GridCraft extension ([`EXT_GC_REPORT`]) that says the same, in terms of field names and values.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::read::{FieldIn, item_label_el, item_value_el};
use super::write::item_xml;
use super::{
    CellRef, DateSystem, EXT_GC_REPORT, El, HashMap, NS_GC, PivotDataCell, PivotItemRef, PivotTable, RangeRef, Sheet, Value, esc_attr, label,
};

/// Most value cells of a report indexed, the engine's own limit for a report.
const MAX_CELLS: usize = 1_000_000;

/// A row or column of the report's data area.
#[derive(Clone, Debug, Default, PartialEq)]
struct Line {
    /// Its row or column on the report, from the report's top-left cell.
    at: u32,
    items: Vec<PivotItemRef>,
    /// The value field it shows, when Σ Values is on its axis.
    data: Option<usize>,
}

/// The value cells of the report at `report` (with its filters; `body` without them) as the file
/// describes it. `None` when the file doesn't, or not for this report's size, or it groups items:
/// the index is then built from the source.
pub(super) fn read(x: &El, fields: &[FieldIn], body: RangeRef, report: RangeRef, sheet: &Sheet, sys: DateSystem) -> Option<Vec<PivotDataCell>> {
    let data: Vec<(&str, &str)> = x
        .child("dataFields")?
        .kids("dataField")
        .map(|d| {
            let source = fields.get(d.attr_u32("fld")? as usize)?.name.as_str();
            Some((d.attr("name").unwrap_or(source), source))
        })
        .collect::<Option<_>>()?;
    let (rows, cols) = match kept_lines(x, sys) {
        Some(lines) => lines,
        None => {
            let loc = x.child("location")?;
            let first_row = body.start.row.checked_sub(report.start.row)?.checked_add(loc.attr_u32("firstDataRow")?)?;
            let first_col = loc.attr_u32("firstDataCol")?;
            let height = body.height().checked_sub(loc.attr_u32("firstDataRow")?)?;
            let width = body.width().checked_sub(first_col)?;
            (axis_lines(x, fields, "rowFields", "rowItems", first_row, height)?, axis_lines(x, fields, "colFields", "colItems", first_col, width)?)
        }
    };
    if rows.len().checked_mul(cols.len())? > MAX_CELLS {
        return None;
    }
    let mut cells = Vec::new();
    for row in &rows {
        for col in &cols {
            let at = CellRef::new(report.start.row.checked_add(row.at)?, report.start.col.checked_add(col.at)?);
            // An empty cell has no value to find: no records, or a group's row without a subtotal.
            if !report.contains(at) || sheet.value(at).is_empty() {
                continue;
            }
            let field = match (row.data.or(col.data), data.as_slice()) {
                (Some(i), _) => data.get(i),
                (None, [one]) => Some(one),
                (None, _) => None,
            };
            let Some((caption, source)) = field else { continue };
            cells.push(PivotDataCell {
                data_field: (*caption).to_string(),
                source_col: (*source).to_string(),
                items: row.items.iter().chain(&col.items).cloned().collect(),
                row: row.at,
                col: col.at,
            });
        }
    }
    (!cells.is_empty()).then_some(cells)
}

/// The lines of an axis from its `<rowItems>` or `<colItems>` (`items_tag`), which must be exactly
/// `count`: the first is at `first`.
fn axis_lines(x: &El, fields: &[FieldIn], fields_tag: &str, items_tag: &str, first: u32, count: u32) -> Option<Vec<Line>> {
    let axis: Vec<i64> = x.child(fields_tag).map(|e| e.kids("field").map(|f| f.attr_i64("x")).collect::<Option<_>>()).unwrap_or(Some(vec![]))?;
    let has_values = axis.contains(&-2);
    // Each level's items as `<items>` lists them; `None` for Σ Values.
    let levels: Vec<Option<(&FieldIn, Vec<&El>)>> = axis
        .iter()
        .map(|&i| {
            if i == -2 {
                return Some(None);
            }
            let i = usize::try_from(i).ok()?;
            let field = fields.get(i).filter(|f| f.group.is_none())?;
            let listed = x.child("pivotFields")?.kids("pivotField").nth(i)?.child("items")?.kids("item").collect();
            Some(Some((field, listed)))
        })
        .collect::<Option<_>>()?;
    let lines: Vec<&El> = x.child(items_tag)?.kids("i").collect();
    if u32::try_from(lines.len()).ok()? != count {
        return None;
    }
    let mut out = Vec::new();
    // The items of the line above, whose first `r` a line repeats.
    let mut path: Vec<usize> = Vec::new();
    for (at, line) in (first..).zip(lines) {
        path.truncate(line.attr_u32("r").unwrap_or(0) as usize);
        path.extend(line.kids("x").map(|x| x.attr_u32("v").unwrap_or(0) as usize));
        let items = match line.attr("t").unwrap_or("data") {
            "grand" => Some(vec![]),
            "data" | "default" => path
                .iter()
                .zip(&levels)
                .filter_map(|(v, level)| {
                    let (field, listed) = level.as_ref()?;
                    let item = listed.get(*v).and_then(|it| it.attr_u32("x")).map(|x| x as usize);
                    Some(item.and_then(|k| {
                        let (label, value) = (field.labels().get(k)?.clone(), field.values.get(k)?.clone());
                        Some(PivotItemRef { field: field.name.clone(), label, value })
                    }))
                })
                .collect(),
            // A blank line, or a subtotal by a function of its own.
            _ => None,
        };
        if let Some(items) = items {
            out.push(Line { at, items, data: has_values.then(|| line.attr_u32("i").unwrap_or(0) as usize) });
        }
    }
    Some(out)
}

/// The lines [`ext`] wrote.
fn kept_lines(x: &El, sys: DateSystem) -> Option<(Vec<Line>, Vec<Line>)> {
    let ext = x.child("extLst")?.kids("ext").find(|e| e.attr("uri") == Some(EXT_GC_REPORT))?;
    let report = ext.child("report")?;
    let lines = |tag: &str| -> Option<Vec<Line>> {
        report
            .kids(tag)
            .map(|l| {
                let items = l
                    .kids("item")
                    .map(|it| {
                        let v = it.children.first()?;
                        Some(PivotItemRef { field: it.attr("field")?.to_string(), label: item_label_el(v, sys), value: item_value_el(v, sys) })
                    })
                    .collect::<Option<_>>()?;
                Some(Line { at: l.attr_u32("at")?, items, data: l.attr_u32("data").map(|d| d as usize) })
            })
            .collect()
    };
    Some((lines("row")?, lines("col")?))
}

/// The extension that keeps where the report shows its values, for a report as a file stored it;
/// empty for any other, whose index is built from the source.
pub(super) fn ext(pt: &PivotTable) -> String {
    let Some(cells) = pt.data_index.cells().filter(|_| pt.data_index.is_of_stored_report()) else { return String::new() };
    let on_rows = |field: &str| pt.rows.iter().any(|f| f.source_col == field);
    // The lines by position. A line shows one value field when Σ Values is on its axis, or when
    // there is only one.
    let mut axes = [BTreeMap::new(), BTreeMap::new()];
    let value_index: HashMap<&str, usize> = pt.values.iter().enumerate().map(|(i, v)| (v.name.as_str(), i)).collect();
    for c in cells {
        let Some(data) = value_index.get(c.data_field.as_str()).copied() else { return String::new() };
        for (axis, at, rows) in axes.iter_mut().zip([(c.row, true), (c.col, false)]).map(|(axis, (at, rows))| (axis, at, rows)) {
            let line = axis.entry(at).or_insert_with(|| {
                let items: Vec<&PivotItemRef> = c.items.iter().filter(|it| on_rows(&it.field) == rows).collect();
                (items, Some(data))
            });
            if line.1 != Some(data) {
                line.1 = None;
            }
        }
    }
    let mut s = format!("<ext uri=\"{EXT_GC_REPORT}\" xmlns:gc=\"{NS_GC}\"><gc:report>");
    for (axis, tag) in axes.iter().zip(["row", "col"]) {
        for (at, (items, data)) in axis {
            let _ = write!(s, "<gc:{tag} at=\"{at}\"");
            if let Some(d) = data {
                let _ = write!(s, " data=\"{d}\"");
            }
            s.push('>');
            for it in items {
                // The item's value, as a cache writes it; an item known by its label only is text.
                let value = if label(&it.value) == it.label { it.value.clone() } else { Value::text(it.label.as_str()) };
                let xml = item_xml(&value, DateSystem::D1900, false).replacen('<', "<gc:", 1);
                let _ = write!(s, "<gc:item field=\"{}\">{xml}</gc:item>", esc_attr(&it.field));
            }
            let _ = write!(s, "</gc:{tag}>");
        }
    }
    s.push_str("</gc:report></ext>");
    s
}
