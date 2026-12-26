//! Names of number items in a PivotTable's settings. The report shows a number item as its source
//! cells are formatted (`$1,250.00`), and that is the name a filter or a collapsed item set in the
//! app has. An XLSX file has only the number (`1250`), so a report opened from one has that name.

use super::{HashMap, HashSet, PivotDateGroup, PivotTable, Source, Value, Workbook, item_label, number_to_text, read_source};

/// Most names one setting may grow to when several numbers share a label.
const MAX_NAMES: usize = 100_000;

/// The number items of one source column: each label (lower case) with the unformatted numbers shown
/// under it. `None` when every number is shown unformatted.
fn numbers_by_label(wb: &Workbook, src: &Source, col: usize) -> Option<HashMap<String, Vec<String>>> {
    let fmt = src.formats.get(col).map_or("General", String::as_str);
    let mut names: HashMap<String, Vec<String>> = HashMap::new();
    let mut seen = HashSet::new();
    let mut differs = false;
    for v in src.rows.iter().filter_map(|r| r.get(col)) {
        let Value::Number(n) = v else { continue };
        if seen.insert(n.to_bits()) {
            let (label, number) = (item_label(wb, v, PivotDateGroup::None, fmt), number_to_text(*n));
            differs |= label != number;
            names.entry(label.to_lowercase()).or_default().push(number);
        }
    }
    differs.then_some(names)
}

/// What the report shows for the item `name` stands for: its label when `name` is a bare number.
pub(super) fn shown_name(wb: &Workbook, src: &Source, col: usize, name: &str) -> String {
    let fmt = src.formats.get(col).map_or("General", String::as_str);
    let numbers = || src.rows.iter().filter_map(|r| r.get(col)).filter(|v| matches!(v, Value::Number(_)));
    let label = |v: &Value| item_label(wb, v, PivotDateGroup::None, fmt);
    if fmt == "General" || numbers().any(|v| label(v).eq_ignore_ascii_case(name)) {
        return name.to_string();
    }
    numbers().find(|v| matches!(v, Value::Number(n) if number_to_text(*n).eq_ignore_ascii_case(name))).map_or_else(|| name.to_string(), label)
}

/// `names` with each label replaced by the numbers it stands for.
fn unformatted(names: &[String], numbers: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut had = HashSet::new();
    let each = names.iter().flat_map(|name| numbers.get(&name.to_lowercase()).map_or(std::slice::from_ref(name), Vec::as_slice));
    each.filter(|n| had.insert(n.to_lowercase())).take(MAX_NAMES).cloned().collect()
}

/// `pt` with its number items named as an XLSX file names them, or `None` when nothing changes.
fn table_for_file(wb: &Workbook, sheet: usize, pt: &PivotTable) -> Option<PivotTable> {
    let named = |f: &gridcraft_model::PivotField| !f.collapsed_items.is_empty();
    if pt.filters.iter().all(|f| f.selected.is_none()) && !pt.rows.iter().chain(&pt.columns).any(named) {
        return None;
    }
    let src = read_source(wb, &pt.source, sheet).ok()?;
    let numbers = |field: &str| src.col(field).and_then(|c| numbers_by_label(wb, &src, c));
    let mut out = pt.clone();
    for f in &mut out.filters {
        // A date group's items are named by the group.
        let grouped =
            pt.rows.iter().chain(&pt.columns).any(|r| r.date_group != PivotDateGroup::None && r.source_col.eq_ignore_ascii_case(&f.source_col));
        if let Some(selected) = f.selected.as_mut().filter(|_| !grouped)
            && let Some(numbers) = numbers(&f.source_col)
        {
            *selected = unformatted(selected, &numbers);
        }
    }
    for f in out.rows.iter_mut().chain(&mut out.columns).filter(|f| named(f) && f.date_group == PivotDateGroup::None) {
        if let Some(numbers) = numbers(&f.source_col) {
            f.collapsed_items = unformatted(&f.collapsed_items, &numbers);
        }
    }
    (out != *pt).then_some(out)
}

/// The workbook with the number items its PivotTables' settings name written as an XLSX file names
/// them, or `None` when nothing changes. Without this a filter on formatted numbers matches no item
/// in the file and is lost.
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
