//! Close & Load: writing a query result into a worksheet table (a new worksheet named after the
//! query, or a cell of an existing one), and rewriting that table on refresh.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gridcraft_core::{CellRef, MAX_COLS as SHEET_COLS, MAX_ROWS as SHEET_ROWS, RangeRef, Value};
use gridcraft_formula::Expr;
use gridcraft_formula::adjust::shift_relative;
use gridcraft_model::query::{ColType, LoadTo, Query, QueryLoad};
use gridcraft_model::{Cell, FilterCriterion, Formula, NumFmt, Sheet, StyleId, Table, TableColumn, TotalsFn};

use super::{QResult, QTable};
use crate::cmd::Ctx;

/// Most characters a cell holds.
const MAX_CELL_TEXT: usize = 32_767;

/// Where a result was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub sheet: usize,
    pub table: String,
    pub range: RangeRef,
    /// Index of a worksheet this load added (the caller keeps per-sheet selections in step).
    pub new_sheet: Option<usize>,
}

/// A sheet name from a query name: Excel's forbidden characters dropped, at most 31 characters,
/// made unique (`Sales (2)`).
pub fn sheet_name_for(wb: &gridcraft_model::Workbook, query: &str) -> String {
    let base: String = query.chars().filter(|c| !matches!(c, ':' | '\\' | '/' | '?' | '*' | '[' | ']') && !c.is_control()).collect();
    let base = base.trim().trim_matches('\'').trim();
    let base: String = if base.is_empty() || base.eq_ignore_ascii_case("History") { "Query".into() } else { base.chars().take(31).collect() };
    if wb.check_sheet_name(&base, None).is_ok() {
        return base;
    }
    for n in 2..10_000 {
        let suffix = format!(" ({n})");
        let stem: String = base.chars().take(31usize.saturating_sub(suffix.chars().count())).collect();
        let cand = format!("{}{suffix}", stem.trim_end());
        if wb.check_sheet_name(&cand, None).is_ok() {
            return cand;
        }
    }
    wb.next_sheet_name()
}

/// A table name from a query name (`Sales Data` → `Sales_Data`), valid and unique among tables
/// and defined names.
pub fn table_name_for(wb: &gridcraft_model::Workbook, query: &str) -> String {
    let mut base: String = query.chars().map(|c| if c.is_alphanumeric() || c == '_' || c == '.' { c } else { '_' }).take(200).collect();
    if !base.starts_with(|c: char| c.is_alphabetic() || c == '_') || CellRef::parse(&base).is_some() {
        base = format!("_{base}");
    }
    let taken = |n: &str| wb.table(n).is_some() || wb.names.iter().any(|x| x.name.eq_ignore_ascii_case(n));
    if !taken(&base) {
        return base;
    }
    (2..).map(|k| format!("{base}{k}")).find(|n| !taken(n)).unwrap_or(base)
}

/// The number format a loaded column's cells get from its type.
fn type_format(t: ColType) -> Option<&'static str> {
    match t {
        ColType::Date => Some("m/d/yyyy"),
        ColType::DateTime => Some("m/d/yyyy h:mm"),
        ColType::Time => Some("h:mm:ss"),
        ColType::Percentage => Some("0.00%"),
        _ => None,
    }
}

/// Header names made unique ignoring case (a table's columns must be). One without a name gets the
/// first `Column1`, `Column2`… that none has.
fn table_headers(columns: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(columns.len());
    let mut taken = HashSet::new();
    let given: HashSet<String> = columns.iter().map(|c| c.to_lowercase()).collect();
    let mut free = (1..).map(|n: usize| format!("Column{n}")).filter(|n| !given.contains(&n.to_lowercase()));
    for c in columns {
        let base = if c.trim().is_empty() { free.next().unwrap_or_default() } else { c.chars().take(255).collect() };
        let mut n = base.clone();
        let mut k = 2;
        while !taken.insert(n.to_lowercase()) {
            n = format!("{base}{k}");
            k += 1;
        }
        out.push(n);
    }
    out
}

/// Removes the table `load` wrote, if it is still there, and clears its cells (values gone,
/// formatting kept).
pub fn remove_table(cx: &mut Ctx<'_>, load: &QueryLoad) -> QResult<()> {
    let Ok(Some((si, ti, t))) = old_table(cx, load) else { return Ok(()) };
    let sh = cx.wb.sheet_mut(si).ok_or("The table's sheet is missing.")?;
    if sh.is_protected() {
        return Err(crate::cmd::PROTECTED.into());
    }
    if ti < sh.tables.len() {
        sh.tables.remove(ti);
        clear_values(sh, t.range);
        cx.structural = true;
    }
    Ok(())
}

fn clear_values(sh: &mut Sheet, r: RangeRef) {
    let cells: Vec<(CellRef, StyleId)> = sh.cells.iter_range(r).map(|(c, cell)| (c, cell.style)).collect();
    for (c, style) in cells {
        put(sh, c, Value::Empty, style);
    }
}

/// Stores a value with a style, or nothing at all where both are the default.
fn put(sh: &mut Sheet, c: CellRef, value: Value, style: StyleId) {
    if value.is_empty() && style == StyleId::DEFAULT {
        sh.remove_cell(c);
    } else {
        sh.set_cell(c, Cell { value, formula: None, style, py: None });
    }
}

/// What a column of the loaded table shows: a column of the query's result, or one the user added
/// to the table, which a refresh keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Query(usize),
    Added(usize),
}

/// The columns of a refreshed table, left to right, each with the old column it takes its place
/// from. `old` are the table's columns now, `load` has the ones the last load wrote and `new` are
/// the result's headers; `alike(i, j)` says whether the table's column `i` holds what the result's
/// column `j` does. Columns stay where the user has them; result columns the table never had follow
/// the last one of the query, and columns the query no longer gives go. Those the user deleted stay
/// out: they are added to `load.removed`.
fn layout(old: &[TableColumn], load: &mut QueryLoad, new: &[String], alike: impl Fn(usize, usize) -> bool) -> Vec<(Slot, Option<usize>)> {
    // Each header's first place in a list, for tables of thousands of columns.
    let places = |list: &[String]| {
        let mut map: HashMap<String, usize> = HashMap::with_capacity(list.len());
        for (i, n) in list.iter().enumerate() {
            map.entry(n.to_lowercase()).or_insert(i);
        }
        map
    };
    let result = places(new);
    let in_result = |n: &str| result.get(&n.to_lowercase()).copied();
    // Which of the query's columns each of the table's is.
    let fields: HashMap<u32, usize> = load.fields.iter().copied().zip(0..load.columns.len()).collect();
    let mut here: HashSet<usize> = HashSet::new();
    let mut owner: Vec<Option<usize>> =
        old.iter().map(|c| c.query_field_id.and_then(|f| fields.get(&f)).copied().filter(|k| here.insert(*k))).collect();
    // Cutting a column and pasting it makes a new one. It is the query's only with its header and
    // its data: a column of the user's is never taken for the query's, which would write over it.
    let loaded = places(&load.columns);
    for (i, c) in old.iter().enumerate().filter(|(_, c)| c.query_field_id.is_none()) {
        if let Some(k) = loaded.get(&c.name.to_lowercase())
            && !here.contains(k)
            && in_result(&c.name).is_some_and(|j| alike(i, j))
            && let Some(o) = owner.get_mut(i)
        {
            *o = Some(*k);
            here.insert(*k);
        }
    }
    let mut placed = vec![false; new.len()];
    let mut out = Vec::new();
    for (i, k) in owner.iter().enumerate() {
        match k.and_then(|k| load.columns.get(k)) {
            Some(n) => {
                if let Some(j) = in_result(n)
                    && let Some(p) = placed.get_mut(j).filter(|p| !**p)
                {
                    *p = true;
                    out.push((Slot::Query(j), Some(i)));
                }
            }
            None => out.push((Slot::Added(i), Some(i))),
        }
    }
    let mut removed: HashSet<String> = load.removed.iter().map(|n| n.to_lowercase()).collect();
    for (_, n) in load.columns.iter().enumerate().filter(|(k, _)| !here.contains(k)) {
        if removed.insert(n.to_lowercase()) {
            load.removed.push(n.clone());
        }
    }
    let end = out.iter().rposition(|(s, _)| matches!(s, Slot::Query(_))).map_or(0, |i| i + 1);
    let fresh: Vec<(Slot, Option<usize>)> = placed
        .iter()
        .zip(new)
        .enumerate()
        .filter(|(_, (p, n))| !**p && !removed.contains(&n.to_lowercase()))
        .map(|(j, _)| (Slot::Query(j), None))
        .collect();
    out.splice(end..end, fresh);
    out
}

/// The ids of the result's columns `headers`: the ones `load` has for those it loaded before, and
/// new ones that no column in the workbook has.
fn field_ids(wb: &gridcraft_model::Workbook, load: &QueryLoad, headers: &[String]) -> Vec<u32> {
    let in_tables = wb.sheets.iter().flat_map(|s| &s.tables).flat_map(|t| &t.columns).filter_map(|c| c.query_field_id);
    let in_queries = wb.queries.iter().flat_map(|q| q.load.fields.iter().copied());
    let mut next = in_tables.chain(in_queries).max().unwrap_or(0);
    let known: HashMap<String, u32> = load.columns.iter().map(|n| n.to_lowercase()).zip(load.fields.iter().copied()).collect();
    headers
        .iter()
        .map(|h| {
            known.get(&h.to_lowercase()).copied().unwrap_or_else(|| {
                next = next.saturating_add(1);
                next
            })
        })
        .collect()
}

/// Whether column `i` of the table `o` holds what column `j` of `t` does, give or take the rows
/// that changed: more than half of its first values are in the other.
fn alike(sh: &Sheet, o: &Table, i: usize, t: &QTable, j: usize) -> bool {
    let col = o.range.start.col.saturating_add(i as u32);
    let Some(d) = o.data_range() else { return false };
    let cells: Vec<&Cell> =
        (d.start.row..=d.end.row).filter_map(|r| sh.cell(CellRef::new(r, col))).filter(|c| !c.value.is_empty()).take(100).collect();
    if cells.iter().any(|c| c.formula.is_some()) {
        return false;
    }
    let known: HashSet<String> = t.rows.iter().filter_map(|r| r.get(j)).map(|v| format!("{:?}", cell_value(v))).collect();
    let found = cells.iter().filter(|c| known.contains(&format!("{:?}", c.value))).count();
    found * 2 > cells.len()
}

/// The table a refresh rewrites: its sheet, its place among the sheet's tables, and a copy.
type Old = (usize, usize, Table);

fn old_table(cx: &Ctx<'_>, load: &QueryLoad) -> QResult<Option<Old>> {
    let Some(name) = load.table.as_deref() else { return Ok(None) };
    let gone = || format!("The table '{name}' this query loaded into is gone. Choose again where to load the query.");
    let (si, ti) = cx.wb.table(name).ok_or_else(gone)?;
    let t = cx.wb.sheet(si).and_then(|sh| sh.tables.get(ti)).cloned().ok_or_else(gone)?;
    // Another table made later under the same name isn't the query's to overwrite.
    let ours = t.columns.iter().any(|c| c.query_field_id.is_some_and(|f| load.fields.contains(&f)));
    if ours { Ok(Some((si, ti, t))) } else { Err(gone()) }
}

/// Where a first load goes: the sheet and cell chosen, else a new worksheet after the active one.
fn first_place(cx: &mut Ctx<'_>, q: &Query) -> QResult<(usize, CellRef, Option<usize>)> {
    if let Some(sheet) = q.load.sheet.as_deref() {
        let si = cx.wb.sheet_index(sheet).ok_or_else(|| format!("There is no sheet named '{sheet}'."))?;
        let at = q.load.cell.as_deref().unwrap_or("A1");
        let at = CellRef::parse(&at.replace('$', "")).ok_or_else(|| format!("'{at}' isn't a cell reference."))?;
        return Ok((si, at, None));
    }
    if cx.wb.protected_structure {
        return Err("The workbook is protected and cannot be changed.".into());
    }
    let at = (cx.wb.active_sheet() + 1).min(cx.wb.sheets.len());
    let name = sheet_name_for(&cx.wb, &q.name);
    crate::cmd::sheet::insert_empty_sheet(&mut cx.wb, at, name);
    cx.wb.set_active_sheet(at);
    *cx.sel = crate::Selection::default();
    Ok((at, CellRef::new(0, 0), Some(at)))
}

/// Refuses to write over anything the table doesn't hold already.
fn check_free(sh: &Sheet, range: RangeRef, old: Option<(usize, RangeRef)>) -> QResult<()> {
    if sh.is_protected() {
        return Err(crate::cmd::PROTECTED.into());
    }
    if sh.tables.iter().enumerate().any(|(i, x)| old.is_none_or(|(ti, _)| ti != i) && x.range.intersects(&range)) {
        return Err("The query's table would overlap another table. Load it somewhere else.".into());
    }
    if sh.merges.iter().any(|m| m.intersects(&range)) {
        return Err("The query's table would overlap merged cells. Load it somewhere else.".into());
    }
    let taken =
        |c: CellRef, cell: &Cell| !old.is_some_and(|(_, o)| o.contains(c)) && (cell.formula.is_some() || cell.py.is_some() || !cell.value.is_empty());
    if sh.cells.iter_range(range).any(|(c, cell)| taken(c, cell)) || sh.pivots.iter().any(|p| p.last_range.is_some_and(|r| r.intersects(&range))) {
        return Err("The query's data would overwrite cells that hold data. Clear them or load the query somewhere else.".into());
    }
    Ok(())
}

/// The cells an old table's column gives the refreshed one: its data cells top to bottom, the
/// totals cell, and the formula a calculated column fills new rows with.
struct OldColumn {
    data: Vec<Option<Cell>>,
    totals: Option<Cell>,
    fill: Option<Expr>,
}

impl OldColumn {
    fn read(sh: &Sheet, t: &Table, i: usize) -> OldColumn {
        let col = t.range.start.col.saturating_add(i as u32);
        let data: Vec<Option<Cell>> =
            t.data_range().map(|d| (d.start.row..=d.end.row).map(|r| sh.cell(CellRef::new(r, col)).cloned()).collect()).unwrap_or_default();
        let totals = t.totals_row.then(|| sh.cell(CellRef::new(t.range.end.row, col)).cloned()).flatten();
        // As when a table grows by typing: calculated when the last row holds the first row's
        // formula, moved down.
        let expr = |c: Option<&Option<Cell>>| c.and_then(Option::as_ref).and_then(|c| c.formula.as_ref()).and_then(|f| f.expr());
        let rows = data.len().saturating_sub(1) as i64;
        let fill = expr(data.first()).filter(|first| expr(data.last()).is_some_and(|last| shift_relative(first.clone(), rows, 0) == last));
        OldColumn { data, totals, fill }
    }
    /// The style of data row `r`; rows past the old ones look like the last.
    fn style(&self, r: usize) -> StyleId {
        self.data.get(r).or(self.data.last()).and_then(Option::as_ref).map_or(StyleId::DEFAULT, |c| c.style)
    }
    /// The cell a column the user added has in data row `r`.
    fn cell(&self, r: usize) -> Option<Cell> {
        if let Some(c) = self.data.get(r) {
            return c.clone();
        }
        let formula = self.fill.clone().map(|e| Arc::new(Formula::from_expr(shift_relative(e, r as i64, 0))));
        let style = self.style(r);
        (formula.is_some() || style != StyleId::DEFAULT).then_some(Cell { value: Value::Empty, formula, style, py: None })
    }
}

/// Writes query `qi`'s result `t` as a worksheet table: over the table it loaded before (same
/// place, name, style, filters and totals row, with the columns the user added), else at its Load
/// To target (an existing sheet's cell, or a new worksheet).
pub fn write(cx: &mut Ctx<'_>, qi: usize, t: &QTable) -> QResult<Loaded> {
    let q = cx.wb.queries.get(qi).cloned().ok_or("The query is missing.")?;
    if q.load.to == LoadTo::ConnectionOnly {
        return Err("The query only creates a connection.".into());
    }
    let headers = if t.columns.is_empty() { vec!["Column1".to_string()] } else { table_headers(&t.columns) };
    let old = old_table(cx, &q.load)?;
    let (si, anchor, new_sheet) = match &old {
        Some((si, _, t)) => (*si, t.range.start, None),
        None => first_place(cx, &q)?,
    };
    let mut load = q.load.clone();
    let slots: Vec<(Slot, Option<usize>)> = match &old {
        Some((.., o)) => {
            let sh = cx.wb.sheet(si).ok_or("The sheet is missing.")?;
            layout(&o.columns, &mut load, &headers, |i, j| alike(sh, o, i, t, j))
        }
        None => (0..headers.len()).map(|j| (Slot::Query(j), None)).collect(),
    };
    if !slots.iter().any(|(s, _)| matches!(s, Slot::Query(_))) {
        return Err("The query's result has none of the columns its table shows.".into());
    }
    let fields = field_ids(&cx.wb, &load, &headers);
    let (header, totals) = old.as_ref().map_or((true, false), |(.., o)| (o.header_row, o.totals_row));
    let data_rows = t.rows.len().max(1);
    let first = anchor.row.saturating_add(u32::from(header));
    let last = u32::try_from(data_rows).ok().and_then(|n| first.checked_add(n - 1));
    let end = CellRef::new(
        last.and_then(|r| r.checked_add(u32::from(totals))).unwrap_or(u32::MAX),
        u32::try_from(slots.len()).ok().and_then(|n| anchor.col.checked_add(n.saturating_sub(1))).unwrap_or(u32::MAX),
    );
    let (Some(last), true, true) = (last, end.row < SHEET_ROWS, end.col < SHEET_COLS) else {
        return Err("The query result doesn't fit on the worksheet from that cell.".into());
    };
    let range = RangeRef::new(anchor, end);
    let sh = cx.wb.sheet(si).ok_or("The sheet is missing.")?;
    check_free(sh, range, old.as_ref().map(|(_, ti, o)| (*ti, o.range)))?;

    if let Some((.., o)) = &old {
        let col = |i: usize| anchor.col.saturating_add(i as u32);
        let to: HashMap<usize, u32> = slots.iter().enumerate().filter_map(|(k, (_, from))| Some(((*from)?, col(k)))).collect();
        let moves: Vec<(u32, Option<u32>)> =
            (0..o.columns.len()).map(|i| (col(i), to.get(&i).copied())).filter(|(from, to)| *to != Some(*from)).collect();
        let fresh = |(_, from): &(Slot, Option<usize>)| from.is_none();
        let new = (col(slots.iter().position(fresh).unwrap_or(0)), slots.iter().filter(|s| fresh(s)).count() as u32);
        let rows = (o.range.start.row, o.range.end.row);
        crate::cmd::sheet::rearrange_columns(cx, si, rows, &moves, new, o.range.end.col).map_err(|e| e.to_string())?;
    }
    let sh = cx.wb.sheet(si).ok_or("The sheet is missing.")?;
    let mut olds: Vec<Option<OldColumn>> = slots.iter().map(|(_, from)| Some(OldColumn::read(sh, &old.as_ref()?.2, (*from)?))).collect();
    // Rows a filter hides show again: the filter is applied to the new values once they are in.
    let filtered = if old.is_some() { crate::cmd::data::rows_hidden_by_filters(&cx.wb, si) } else { Default::default() };
    // The number format each query column's type asks for.
    let formats: Vec<StyleId> = slots
        .iter()
        .map(|(slot, _)| match slot {
            Slot::Query(j) => t.types.get(*j).and_then(|ty| type_format(*ty)),
            Slot::Added(_) => None,
        })
        .map(|f| f.map_or(StyleId::DEFAULT, |f| cx.wb.styles.derive(StyleId::DEFAULT, |s| s.num_fmt = NumFmt::new(f))))
        .collect();
    let id = cx.wb.next_object_id();
    let name = match &old {
        Some((.., o)) => o.name.clone(),
        None => table_name_for(&cx.wb, &q.name),
    };

    let sh = cx.wb.sheet_mut(si).ok_or("The sheet is missing.")?;
    if let Some((.., o)) = &old {
        let below = o.range.start.row.saturating_add(u32::from(o.header_row));
        if below <= o.range.end.row {
            let body = RangeRef::new(CellRef::new(below, o.range.start.col), o.range.end);
            let cells: Vec<CellRef> = sh.cells.iter_range(body).map(|(c, _)| c).collect();
            for c in cells {
                sh.remove_cell(c);
            }
        }
        if let Some(d) = o.data_range() {
            for row in (d.start.row..=d.end.row).filter(|r| filtered.contains(r)) {
                if let Some(r) = sh.rows.get_mut(&row) {
                    r.hidden = false;
                }
            }
        }
        // Header cells past the last column go; the others keep their look.
        if o.header_row && o.range.end.col > end.col {
            clear_values(sh, RangeRef::new(CellRef::new(anchor.row, end.col.saturating_add(1)), CellRef::new(anchor.row, o.range.end.col)));
        }
    }
    let mut columns: Vec<TableColumn> = Vec::with_capacity(slots.len());
    // The names of the user's columns, which formulas use: one of the query's gives way to them.
    let mut taken: HashSet<String> = slots
        .iter()
        .filter(|(s, _)| matches!(s, Slot::Added(_)))
        .filter_map(|(_, from)| old.as_ref()?.2.columns.get((*from)?))
        .map(|c| c.name.to_lowercase())
        .collect();
    let given: HashSet<String> = headers.iter().map(|h| h.to_lowercase()).collect();
    // The query's columns get their headers back; formulas that use the ones typed over them follow.
    let mut renames = Vec::new();
    for (k, (slot, from)) in slots.iter().enumerate() {
        let col = anchor.col.saturating_add(k as u32);
        let was = olds.get_mut(k).and_then(Option::take);
        let kept = from.zip(old.as_ref()).and_then(|(i, (.., o))| o.columns.get(i).cloned());
        let column = match (slot, kept) {
            (Slot::Query(j), kept) => {
                let header = headers.get(*j).cloned().unwrap_or_default();
                let mut name = header.clone();
                let mut n = 2;
                while !taken.insert(name.to_lowercase()) || (name != header && given.contains(&name.to_lowercase())) {
                    name = format!("{header}{n}");
                    n += 1;
                }
                let query_field_id = fields.get(*j).copied();
                if let Some((c, (.., o))) = kept.as_ref().zip(old.as_ref()).filter(|(c, _)| c.name != name) {
                    renames.push((si, o.name.clone(), range, c.name.clone(), name.clone()));
                }
                match kept {
                    Some(c) => TableColumn { name, query_field_id, ..c },
                    None => {
                        TableColumn { name, totals: TotalsFn::None, totals_label: None, formula: None, unique_name: None, query_field_id, xml: None }
                    }
                }
            }
            (Slot::Added(_), Some(c)) => c,
            (Slot::Added(_), None) => continue,
        };
        if header {
            let c = CellRef::new(anchor.row, col);
            put(sh, c, Value::text(column.name.as_str()), sh.style_id(c));
        }
        let format = formats.get(k).copied().unwrap_or(StyleId::DEFAULT);
        for r in 0..data_rows {
            let c = CellRef::new(first.saturating_add(r as u32), col);
            match slot {
                Slot::Query(j) => {
                    let style = match was.as_ref().map_or(StyleId::DEFAULT, |w| w.style(r)) {
                        StyleId::DEFAULT => format,
                        own => own,
                    };
                    put(sh, c, t.rows.get(r).and_then(|row| row.get(*j)).map(cell_value).unwrap_or_default(), style);
                }
                Slot::Added(_) => {
                    if let Some(cell) = was.as_ref().and_then(|w| w.cell(r)) {
                        sh.set_cell(c, cell);
                    }
                }
            }
        }
        if let Some(cell) = was.and_then(|w| w.totals) {
            sh.set_cell(CellRef::new(end.row, col), cell);
        }
        columns.push(column);
    }
    match &old {
        Some((_, ti, o)) => {
            // Criteria follow their column, and go with it.
            let moved = |criteria: &[(u32, FilterCriterion)]| -> Vec<(u32, FilterCriterion)> {
                let to = |i: u32| slots.iter().position(|(_, from)| *from == Some(i as usize)).map(|k| k as u32);
                criteria.iter().filter_map(|(i, c)| Some((to(*i)?, c.clone()))).collect()
            };
            let filter = moved(&o.filter);
            // Filtering a table here puts the criteria on the sheet's AutoFilter, over the table.
            if let Some(af) = sh.autofilter.as_mut().filter(|af| af.range.start == o.range.start && o.range.contains(af.range.end)) {
                af.criteria = moved(&af.criteria);
                af.range = RangeRef::new(anchor, CellRef::new(last, end.col));
            }
            if let Some(slot) = sh.tables.get_mut(*ti) {
                *slot = Table { range, columns, filter, ..o.clone() };
            }
            if let Some(d) = o.data_range() {
                let end = CellRef::new(d.end.row, d.end.col.max(end.col));
                follow_rows(sh, RangeRef::new(d.start, end), last);
            }
            cx.filter_resorts.push((si, RangeRef::new(CellRef::new(first, anchor.col), CellRef::new(last, end.col)), filtered));
        }
        None => {
            sh.tables.push(Table {
                id,
                name: name.clone(),
                range,
                header_row: true,
                totals_row: false,
                columns,
                style: "TableStyleMedium2".to_string(),
                banded_rows: true,
                banded_cols: false,
                first_col: false,
                last_col: false,
                filter_button: true,
                filter: vec![],
                table_type: None,
                connection_id: None,
                query_table: None,
            });
        }
    }
    // A column that was in the table keeps the width it had.
    let new = slots.iter().enumerate().filter_map(|(k, (slot, from))| match (slot, from) {
        (Slot::Query(j), None) => Some((anchor.col.saturating_add(k as u32), *j)),
        _ => None,
    });
    fit_columns(sh, new, &headers, t);
    crate::tables::follow_renames(&mut cx.wb, &renames);
    cx.structural = true;
    if let Some(q) = cx.wb.queries.get_mut(qi) {
        q.load.table = Some(name.clone());
        q.load.columns = headers;
        q.load.fields = fields;
        q.load.removed = load.removed;
    }
    Ok(Loaded { sheet: si, table: name, range, new_sheet })
}

/// A result's value as a cell holds it. An error leaves the cell empty, as in Excel, so the sums
/// over the column still work; the command says how many there were.
fn cell_value(v: &Value) -> Value {
    match v {
        Value::Text(s) if s.chars().count() > MAX_CELL_TEXT => Value::text(s.chars().take(MAX_CELL_TEXT).collect::<String>()),
        Value::Array(_) | Value::Error(_) => Value::Empty,
        v => v.clone(),
    }
}

/// Data validation and conditional formats that covered every data row of the table (`old`, as wide
/// as it is now) cover every row it has now, down to row `last`.
fn follow_rows(sh: &mut Sheet, old: RangeRef, last: u32) {
    let ranges = sh.validations.iter_mut().flat_map(|v| v.ranges.iter_mut()).chain(sh.cond_formats.iter_mut().flat_map(|c| c.ranges.iter_mut()));
    for r in ranges {
        let inside = r.start.col >= old.start.col && r.end.col <= old.end.col;
        if inside && r.start.row == old.start.row && r.end.row == old.end.row {
            r.end.row = last;
        }
    }
}

/// Fits the columns that come to a table, each with its place in the result, to their content,
/// except the ones whose width was set before.
fn fit_columns(sh: &mut Sheet, new: impl Iterator<Item = (u32, usize)>, headers: &[String], t: &QTable) {
    let width = |text: &str| crate::cmd::format::approx_text_width(text, gridcraft_model::DEFAULT_FONT_SIZE, false) + 6.0;
    for (col, j) in new {
        let Some(h) = headers.get(j) else { continue };
        // Room for the filter button.
        let mut w = width(h) + 17.0;
        for v in t.rows.iter().take(200).filter_map(|r| r.get(j)) {
            let text = match (v, t.types.get(j)) {
                (Value::Number(_), Some(ColType::Date)) => "00/00/0000".to_string(),
                (Value::Number(_), Some(ColType::DateTime)) => "00/00/0000 00:00".to_string(),
                _ => v.display(),
            };
            w = w.max(width(&text));
        }
        let e = sh.cols.entry(col).or_default();
        if e.size.is_none() {
            e.set_size(Some(w.clamp(24.0, 400.0).ceil()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_for_sheets_and_tables() {
        let mut wb = gridcraft_model::Workbook::new();
        assert_eq!(sheet_name_for(&wb, "Sales: Q1/Q2"), "Sales Q1Q2");
        assert_eq!(sheet_name_for(&wb, "Sheet1"), "Sheet1 (2)");
        assert_eq!(sheet_name_for(&wb, "''"), "Query");
        assert_eq!(sheet_name_for(&wb, &"x".repeat(40)).chars().count(), 31);
        assert_eq!(table_name_for(&wb, "Sales Data"), "Sales_Data");
        assert_eq!(table_name_for(&wb, "2026 sales"), "_2026_sales");
        assert_eq!(table_name_for(&wb, "A1"), "_A1");
        wb.names_mut().push(gridcraft_model::DefinedName {
            name: "Taken".into(),
            scope: None,
            formula: "1".into(),
            comment: String::new(),
            hidden: false,
        });
        assert_eq!(table_name_for(&wb, "Taken"), "Taken2");
        assert_eq!(table_headers(&["a".into(), "A".into(), String::new()]), vec!["a", "A2", "Column1"]);
    }

    #[test]
    fn a_refresh_keeps_the_columns_where_the_user_has_them() {
        let list = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
        // In `old`, `b=mine` is the query's column `b` under another header; `+b` is the user's.
        let laid = |old: &str, loaded: &str, new: &str, alike: &[(usize, usize)]| {
            let loaded = list(loaded);
            let old: Vec<TableColumn> = old
                .split(' ')
                .map(|c| {
                    let (of, name) = c.split_once('=').unwrap_or((c, c));
                    TableColumn {
                        name: name.trim_start_matches('+').into(),
                        totals: TotalsFn::None,
                        totals_label: None,
                        formula: None,
                        unique_name: None,
                        query_field_id: loaded.iter().position(|n| n == of).map(|k| k as u32 + 7),
                        xml: None,
                    }
                })
                .collect();
            let mut load = QueryLoad { fields: (7..).take(loaded.len()).collect(), columns: loaded, ..QueryLoad::default() };
            let slots = layout(&old, &mut load, &list(new), |i, j| alike.contains(&(i, j)));
            (slots.into_iter().map(|(s, _)| s).collect::<Vec<_>>(), load.removed)
        };
        let slots = |old: &str, loaded: &str, new: &str| laid(old, loaded, new, &[]).0;
        use Slot::{Added, Query};
        // One added in the middle and one at the end, and the query's columns swapped by hand.
        assert_eq!(slots("b mine a more", "a b", "a b"), [Query(1), Added(1), Query(0), Added(3)]);
        // A new column of the result comes after the query's others; one it lost goes.
        assert_eq!(slots("a b mine", "a b", "a c"), [Query(0), Query(1), Added(2)]);
        // A header typed over is no added column, whatever the data is now.
        assert_eq!(laid("a b=renamed", "a b", "a b", &[]), (vec![Query(0), Query(1)], vec![]));
        // One that was deleted stays out, and the user's in its place isn't written over, even with
        // the same data or the same header.
        assert_eq!(laid("a mine", "a b", "a b", &[(1, 1)]), (vec![Query(0), Added(1)], list("b")));
        assert_eq!(laid("a +b", "a b", "a b", &[]), (vec![Query(0), Added(1)], list("b")));
        // One cut and pasted, with its header and its data, is still the query's.
        assert_eq!(laid("+b a", "a b", "a b", &[(0, 1)]), (vec![Query(1), Query(0)], vec![]));
    }
}
