//! The two ways a PivotTable's settings name a number item. The report shows it as its source cells
//! are formatted (`$1,250.00`), and settings made in the app use that label. An XLSX file has only
//! the number (`1250`), so settings read from one use its text. `file_names` on the setting says
//! which: the same text can be one item's label and another's number.

use super::{
    HashMap, HashSet, PivotDateGroup, PivotField, PivotFilter, PivotTable, Source, Value, Workbook, item_label, number_to_text, read_source,
};

/// The name of the item a source value belongs to: its label, or what an XLSX file calls it.
pub(super) fn item_name(wb: &Workbook, v: &Value, group: PivotDateGroup, fmt: &str, in_file: bool) -> String {
    match v {
        Value::Number(n) if in_file && group == PivotDateGroup::None => number_to_text(*n),
        Value::Array(_) => item_name(wb, &v.scalar(), group, fmt, in_file),
        _ => item_label(wb, v, group, fmt),
    }
}

/// `names`, naming items of column `col` one way (`from_file`), as they are named the other way.
/// Items that share a label all count, compared as the report compares them. A name of no item stays
/// as it is, unless it would then name one: it is left out.
fn renamed(wb: &Workbook, src: &Source, col: usize, group: PivotDateGroup, fmt: &str, names: &[String], from_file: bool) -> Vec<String> {
    let wanted: HashSet<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut other: HashMap<String, Vec<String>> = HashMap::new();
    let mut taken = HashSet::new();
    let mut seen = HashSet::new();
    for v in src.rows.iter().filter_map(|r| r.get(col)) {
        if matches!(v, Value::Number(n) if !seen.insert(n.to_bits())) {
            continue;
        }
        let name = item_name(wb, v, group, fmt, from_file).to_ascii_lowercase();
        let to = item_name(wb, v, group, fmt, !from_file);
        if wanted.contains(&to.to_ascii_lowercase()) {
            taken.insert(to.to_ascii_lowercase());
        }
        if wanted.contains(&name) {
            let list = other.entry(name).or_default();
            // Repeats of a text item are next to each other in the list or few.
            if list.last() != Some(&to) {
                list.push(to);
            }
        }
    }
    let (mut had, mut asked) = (HashSet::new(), HashSet::new());
    let each = names.iter().filter(|n| asked.insert(n.to_ascii_lowercase())).flat_map(|name| match other.get(&name.to_ascii_lowercase()) {
        Some(to) => to.as_slice(),
        None if taken.contains(&name.to_ascii_lowercase()) => &[],
        None => std::slice::from_ref(name),
    });
    each.filter(|n| had.insert(n.to_ascii_lowercase())).cloned().collect()
}

pub(super) fn format_of<'a>(src: &'a Source, col: usize, field: Option<&'a PivotField>) -> &'a str {
    field.and_then(|f| f.number_format.as_deref()).or_else(|| src.formats.get(col).map(String::as_str)).unwrap_or("General")
}

/// What a report filter's cell shows for its selection: the label the selected items share, or
/// `None` when they have several.
pub(super) fn shown_selection(wb: &Workbook, src: &Source, col: usize, group: PivotDateGroup, f: &PivotFilter, names: &[String]) -> Option<String> {
    let labels = if f.file_names { renamed(wb, src, col, group, format_of(src, col, None), names, true) } else { names.to_vec() };
    match labels.as_slice() {
        [one] => Some(one.clone()),
        [] => Some(String::new()),
        _ => None,
    }
}

/// The items of an axis field that `labels` name, as an XLSX file names them.
pub(crate) fn names_in_file(wb: &Workbook, src: &Source, col: usize, f: &PivotField, labels: &[String]) -> Vec<String> {
    renamed(wb, src, col, f.date_group, format_of(src, col, Some(f)), labels, false)
}

/// `pt` with its filters and collapsed items named as an XLSX file names them, or `None` when no
/// name changes.
fn table_for_file(wb: &Workbook, sheet: usize, pt: &PivotTable) -> Option<PivotTable> {
    let by_label = |f: &PivotField| !f.file_names && !f.collapsed_items.is_empty();
    let filters = pt.filters.iter().any(|f| !f.file_names && f.selected.is_some());
    if !filters && !pt.rows.iter().chain(&pt.columns).any(by_label) {
        return None;
    }
    let src = read_source(wb, &pt.source, sheet).ok()?;
    let mut out = pt.clone();
    let mut changed = false;
    for f in out.filters.iter_mut().filter(|f| !f.file_names) {
        let (Some(selected), Some(c)) = (f.selected.as_mut(), src.col(&f.source_col)) else { continue };
        let axis = pt.rows.iter().chain(&pt.columns).find(|r| r.source_col.eq_ignore_ascii_case(&f.source_col));
        let names = renamed(wb, &src, c, axis.map(|r| r.date_group).unwrap_or_default(), format_of(&src, c, None), selected, false);
        changed |= names != *selected;
        *selected = names;
        f.file_names = true;
    }
    for f in out.rows.iter_mut().chain(&mut out.columns).filter(|f| by_label(f)) {
        let Some(c) = src.col(&f.source_col) else { continue };
        let names = names_in_file(wb, &src, c, f, &f.collapsed_items);
        changed |= names != f.collapsed_items;
        f.collapsed_items = names;
        f.file_names = true;
    }
    changed.then_some(out)
}

/// The workbook with the items its PivotTables' settings name written as an XLSX file names them,
/// or `None` when nothing changes. Without this a filter on formatted numbers matches no item in
/// the file and is lost.
pub(crate) fn with_file_item_names(wb: &Workbook) -> Option<Workbook> {
    let mut changed = Vec::new();
    for (si, sh) in wb.sheets.iter().enumerate() {
        changed.extend(sh.pivots.iter().enumerate().filter_map(|(pi, pt)| Some((si, pi, table_for_file(wb, si, pt)?))));
    }
    if changed.is_empty() {
        return None;
    }
    let mut out = wb.clone();
    for (si, pi, pt) in changed {
        if let Some(slot) = out.sheet_mut(si).and_then(|sh| sh.pivots.get_mut(pi)) {
            *slot = pt;
        }
    }
    Some(out)
}
