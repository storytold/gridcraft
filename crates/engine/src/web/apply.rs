//! Writing web data into the workbook: a first import, and a refresh of the table it made.

use gridcraft_core::{CellRef, MAX_ROWS, RangeRef, Value};
use gridcraft_model::{Cell, NumFmt, Sheet, WebConnection, WebFormat, Workbook};
use serde_json::{Value as Json, json};

use super::read::{self, Field, WebData};
use super::{Import, IntoTable, WebResponse, other};
use crate::cmd::{Ctx, edit};
use crate::{DocState, EngineError, Result, Session};

/// A refusal that leaves the table as it was. `why` never quotes the data or the address.
pub(super) fn refused(why: impl std::fmt::Display) -> EngineError {
    other(format!("The table kept its data: {why}."))
}

pub(super) fn import_failed(why: impl std::fmt::Display) -> EngineError {
    other(format!("Nothing was imported: {why}."))
}

/// What an import can be refused for before anything is fetched.
pub(super) fn check_import(d: &DocState, i: &Import) -> Result<()> {
    if d.wb.web_connections.len() >= gridcraft_model::MAX_WEB_CONNECTIONS {
        return Err(import_failed("the workbook has as many web connections as it can hold"));
    }
    if let Some(name) = &i.name
        && d.wb.web_connections.iter().any(|c| c.name.eq_ignore_ascii_case(name))
    {
        return Err(import_failed("a web connection with that name already exists"));
    }
    let format = i.page_table.clone().map_or(WebFormat::Csv, |table| WebFormat::Html { table, occurrence: i.occurrence });
    if let Some(why) = connection(&d.wb, i, format).problem() {
        return Err(import_failed(why));
    }
    match &i.into {
        Some(table) if !untouched(&d.wb, table) => {
            return Err(import_failed("the table it was for was changed while the data was on its way"));
        }
        Some(table) if d.wb.web_connections.iter().any(|c| c.table_id == Some(table.id)) => {
            return Err(import_failed("another web connection already fills that table"));
        }
        Some(_) => {}
        None if d.wb.protected_structure => return Err(import_failed("the workbook is protected, so it can't get a new sheet")),
        None => {
            if let Some(name) = &i.sheet {
                d.wb.check_sheet_name(name, None).map_err(other)?;
            }
        }
    }
    Ok(())
}

/// The saved format and the data of an import: the page's table it names or the first one that
/// can be read, or the whole response.
fn picked(i: &Import, response: &WebResponse, wb: &Workbook) -> std::result::Result<(WebFormat, WebData), String> {
    let format = match i.format.unwrap_or_else(|| read::sniff(&i.url, response)) {
        "csv" => WebFormat::Csv,
        "json" => WebFormat::Json,
        _ => {
            let tables = read::page_tables(response)?;
            let saved = |t: &super::pages::PageTable| WebFormat::Html { table: t.name.clone(), occurrence: t.occurrence };
            return match &i.page_table {
                Some(name) => {
                    let found = tables.iter().find(|t| t.name == *name && t.occurrence == i.occurrence);
                    let found = found.ok_or("the page has no table with that name")?;
                    Ok((saved(found), read::page_data(found)?))
                }
                None => {
                    let found = tables.iter().find_map(|t| Some((saved(t), read::page_data(t).ok()?)));
                    found.ok_or_else(|| read::NO_TABLE.into())
                }
            };
        }
    };
    let data = read::read(response, &format, wb.date_system)?;
    if data.columns.is_empty() {
        return Err("it holds no records".into());
    }
    Ok((format, data))
}

/// A name for the connection no other has: the one asked for, else the site's.
fn connection_name(wb: &Workbook, i: &Import) -> String {
    let taken = |n: &str| wb.web_connections.iter().any(|c| c.name.eq_ignore_ascii_case(n));
    let base = i.name.clone().unwrap_or_else(|| {
        let host = url::Url::parse(&i.url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| "Web".into());
        host.strip_prefix("www.").unwrap_or(&host).chars().take(WebConnection::MAX_NAME_CHARS - 10).collect()
    });
    if !taken(&base) {
        return base;
    }
    (2u32..).map(|n| format!("{base} ({n})")).find(|n| !taken(n)).unwrap_or(base)
}

/// The connection an import saves, not tied to a table yet.
fn connection(wb: &Workbook, i: &Import, format: WebFormat) -> WebConnection {
    WebConnection {
        name: connection_name(wb, i),
        url: i.url.clone(),
        format,
        table_id: None,
        interval_minutes: i.interval_minutes,
        refresh_on_open: i.refresh_on_open,
        connection_id: None,
        extension_only: false,
    }
}

/// Imports `response` as `i` asks, as one undo step: into a table of its own on a new sheet, or
/// into the table it names. Returns the table's id and the command's answer.
pub(super) fn import(s: &mut Session, i: &Import, response: &WebResponse) -> Result<(u32, Json)> {
    let d = s.doc()?;
    check_import(d, i)?;
    let (format, data) = picked(i, response, &d.wb).map_err(import_failed)?;
    let mut connection = connection(&d.wb, i, format);
    if let Some(why) = connection.problem() {
        return Err(import_failed(why));
    }
    s.grouped("From Web", |s| {
        let id = match &i.into {
            Some(table) => {
                replace(s, table.id, &data)?;
                table.id
            }
            None => new_table(s, i.sheet.as_deref(), &data)?,
        };
        connection.table_id = Some(id);
        let mut answer = json!({"connection": connection.name, "rows": data.rows.len(), "cols": data.columns.len()});
        edit(s, |cx| {
            cx.wb.web_connections.push(connection);
            Ok(())
        })?;
        let wb = &s.doc()?.wb;
        let (si, ti) = by_id(wb, id)?;
        if let Some((sheet, table)) = wb.sheet(si).and_then(|sh| Some((sh, sh.tables.get(ti)?))) {
            answer["sheet"] = json!(sheet.name);
            answer["table"] = json!(table.name);
            answer["range"] = json!(table.range.a1());
        }
        Ok((id, answer))
    })
}

/// A new sheet that holds `data` as a table from A1; the table's id.
fn new_table(s: &mut Session, sheet: Option<&str>, data: &WebData) -> Result<u32> {
    s.execute("home.insertSheet", json!({"name": sheet}))?;
    let si = s.doc()?.wb.active_sheet();
    let width = u32::try_from(data.columns.len()).map_err(other_err)?;
    edit(s, |cx| {
        for (c, name) in (0u32..).zip(&data.columns) {
            cx.sheet_mut(si)?.set_value(CellRef::new(0, c), Value::text(name.as_str()));
            cx.touch(si, CellRef::new(0, c));
        }
        for (r, row) in (1u32..).zip(&data.rows) {
            for (c, field) in (0u32..).zip(row) {
                write(cx, si, CellRef::new(r, c), Some(field), Default::default())?;
            }
        }
        Ok(())
    })?;
    // A table has at least one row under its header, blank when there is no data.
    let height = u32::try_from(data.rows.len()).map_err(other_err)?.max(1);
    let range = RangeRef::new(CellRef::new(0, 0), CellRef::new(height, width - 1));
    s.execute("insert.table", json!({"range": range.a1(), "header": true}))?;
    let _ = s.execute("home.autofitColumnWidth", json!({"cols": RangeRef::cols(0, width - 1).a1()}));
    let wb = &s.doc()?.wb;
    wb.sheet(si).and_then(|sh| sh.tables.last()).map(|t| t.id).ok_or_else(|| import_failed("the table couldn't be made"))
}

fn other_err(e: std::num::TryFromIntError) -> EngineError {
    import_failed(e)
}

/// Refreshes the table with the id `table` from `response`, if its connection is still the one
/// the response was asked for; with `pivots`, the PivotTables that read it too, and the answer
/// says why one couldn't be.
pub(super) fn refresh(s: &mut Session, table: u32, url: &str, format: &WebFormat, pivots: bool, response: &WebResponse) -> Result<Json> {
    let d = s.doc()?;
    let same = d.wb.web_connections.iter().any(|c| c.table_id == Some(table) && c.url == url && c.format == *format);
    if !same {
        return Err(refused("its connection changed while the data was on its way"));
    }
    let data = read::read(response, format, d.wb.date_system).map_err(refused)?;
    let covers = |s: &Session| -> Result<(usize, RangeRef)> {
        let wb = &s.doc()?.wb;
        let (si, ti) = by_id(wb, table)?;
        wb.sheet(si).and_then(|sh| sh.tables.get(ti)).map(|t| (si, t.range)).ok_or_else(|| refused("its table is gone"))
    };
    let (_, old) = covers(s)?;
    let changed = replace(s, table, &data)?;
    let (sheet, new) = covers(s)?;
    // The table grows and shrinks downwards only, so the longer range holds both.
    let held = if new.end.row > old.end.row { new } else { old };
    let errors = if changed && pivots { crate::cmd::pivot::refresh_readers(s, sheet, held)? } else { vec![] };
    Ok(json!({"rows": data.rows.len(), "changed": changed, "errors": errors}))
}

/// Whether the table an import fills covers the cells it did when it was asked for, and nobody has
/// changed them since.
fn untouched(wb: &Workbook, table: &IntoTable) -> bool {
    let at = |wb: &Workbook| by_id(wb, table.id).ok().and_then(|(si, ti)| Some((si, wb.sheet(si)?.tables.get(ti)?.range)));
    let (Some((was, old)), Some((now, new))) = (at(&table.was), at(wb)) else { return false };
    let (Some(was), Some(now)) = (table.was.sheet(was), wb.sheet(now)) else { return false };
    old == new && was.cells.iter_range(old).eq(now.cells.iter_range(new))
}

/// The sheet and place of the only table with the id `table`.
fn by_id(wb: &Workbook, table: u32) -> Result<(usize, usize)> {
    let mut found = None;
    for (si, sh) in wb.sheets.iter().enumerate() {
        for (ti, t) in sh.tables.iter().enumerate() {
            if t.id == table && found.replace((si, ti)).is_some() {
                return Err(refused("its table can't be told from another"));
            }
        }
    }
    found.ok_or_else(|| refused("its table is gone"))
}

/// The table's column each data column goes to, when the data has exactly the table's columns.
fn order(columns: &[&str], data: &WebData) -> Option<Vec<usize>> {
    // JSON's empty array names no column: it is a table without rows.
    if data.columns.is_empty() && data.rows.is_empty() {
        return Some((0..columns.len()).collect());
    }
    let at: std::collections::HashMap<&str, usize> = data.columns.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
    (columns.len() == data.columns.len()).then(|| columns.iter().map(|c| at.get(c).copied()).collect())?
}

/// Whether `format` should be set on a cell that has `now`: a format the person chose stays.
fn takes(now: &NumFmt, format: Option<&NumFmt>) -> bool {
    now.as_str() == "General" && format.is_some_and(|f| f != now)
}

/// Replaces the rows of the table with the id `table` with `data`, all or nothing; whether
/// anything changed. The table grows or shrinks to the rows, and the formulas that read it are
/// recalculated. A cell that gets no data is cleared as Clear Contents clears it.
///
/// Refused, rather than guessed at: data whose columns aren't the table's; a table with a totals
/// row, filter or formulas; and growing into cells that hold anything.
fn replace(s: &mut Session, table: u32, data: &WebData) -> Result<bool> {
    let wb = &s.doc()?.wb;
    let (si, ti) = by_id(wb, table)?;
    let sheet = wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let t = sheet.tables.get(ti).ok_or_else(|| refused("its table is gone"))?;
    let plain = t.header_row
        && !t.totals_row
        && t.table_type.is_none()
        && t.query_table.is_none()
        && t.filter.is_empty()
        && t.columns.iter().all(|c| c.formula.is_none())
        && sheet.autofilter.as_ref().is_none_or(|f| f.criteria.is_empty() || !f.range.intersects(&t.range))
        && !sheet.cells.iter_range(t.range).any(|(_, x)| x.formula.is_some() || x.py.is_some());
    if !plain {
        return Err(refused("a table with a totals row, an active filter or formulas in it can't be refreshed"));
    }
    let columns: Vec<&str> = t.columns.iter().map(|c| c.name.as_str()).collect();
    let order = order(&columns, data).filter(|o| o.len() == t.range.width() as usize);
    let order = order.ok_or_else(|| refused("the columns of the data aren't the table's any more"))?;
    let (start, old_end) = (t.range.start, t.range.end.row);
    let new_end = u32::try_from(data.rows.len().max(1)).ok().and_then(|n| start.row.checked_add(n)).filter(|r| *r < MAX_ROWS);
    let new_end = new_end.ok_or_else(|| refused("the data doesn't fit on the sheet"))?;
    let new = RangeRef::new(start, CellRef::new(new_end, t.range.end.col));
    if new_end != old_end && sheet.is_protected() {
        return Err(refused("a table on a protected sheet keeps its size"));
    }
    if new_end > old_end && taken(sheet, ti, RangeRef::new(CellRef::new(old_end + 1, start.col), new.end)) {
        return Err(refused("the data has more rows, and the cells below the table aren't empty"));
    }
    let field = |row: u32, i: usize| -> Option<&Field> {
        data.rows.get((row - start.row - 1) as usize)?.get(*order.get(i)?).filter(|(value, _)| *value != Value::Empty)
    };
    // New rows look like the last one there was; a heading alone isn't one.
    let like = |i: usize| if old_end > start.row { sheet.style_id(CellRef::new(old_end, start.col + i as u32)) } else { Default::default() };
    let last: Vec<_> = (0..order.len()).map(like).collect();
    // Only what differs is written, so data that hasn't changed leaves the workbook unchanged and
    // makes no undo step, and formulas are recalculated only for what did.
    let mut writes: Vec<(CellRef, Option<&Field>)> = Vec::new();
    for row in start.row + 1..=new_end.max(old_end) {
        for i in 0..order.len() {
            let at = CellRef::new(row, start.col + i as u32);
            let (now, new) = (sheet.cell(at), field(row, i));
            let same = match (now, new) {
                (None, None) => row <= old_end || last.get(i).is_none_or(|style| *style == Default::default()),
                (Some(x), None) => x.value == Value::Empty,
                (None, Some(_)) => false,
                (Some(x), Some((value, format))) => x.value == *value && !takes(&wb.styles.get(x.style).num_fmt, format.as_ref()),
            };
            if !same {
                writes.push((at, new));
            }
        }
    }
    if writes.is_empty() && new == t.range {
        return Ok(false);
    }
    let old = t.range;
    edit(s, |cx| {
        for (at, field) in writes {
            let below = last.get((at.col - start.col) as usize).copied().filter(|_| at.row > old_end).unwrap_or_default();
            write(cx, si, at, field, below)?;
        }
        let sheet = cx.sheet_mut(si)?;
        sheet.tables.get_mut(ti).ok_or_else(|| refused("its table is gone"))?.range = new;
        if let Some(buttons) = sheet.autofilter.as_mut().filter(|f| f.range == old) {
            buttons.range = new;
        }
        // Structured references cover other cells now, as when a table grows. The rows that came or
        // went may all be blank, so a formula that counts them is reached through the first row,
        // which every reference to the table's data holds.
        cx.rebuild_deps = true;
        if new != old {
            cx.grown.extend((new.start.col..=new.end.col).map(|c| (si, CellRef::new(new.start.row + 1, c))));
        }
        Ok(())
    })?;
    Ok(true)
}

/// Writes one field as a value, never a formula; `None` clears the cell and keeps its formatting.
/// A cell without formatting takes `like`, and the format the source needs if it has none.
fn write(cx: &mut Ctx, si: usize, at: CellRef, field: Option<&Field>, like: gridcraft_model::StyleId) -> Result<()> {
    let own = cx.wb.sheet(si).map(|sh| sh.style_id(at)).unwrap_or_default();
    let mut style = if own == Default::default() { like } else { own };
    let value = match field {
        Some((value, format)) => {
            if let Some(format) = format.as_ref().filter(|f| takes(&cx.wb.styles.get(style).num_fmt, Some(f))) {
                style = cx.wb.styles.derive(style, |st| st.num_fmt = format.clone());
            }
            value.clone()
        }
        None if style == Default::default() => {
            cx.sheet_mut(si)?.remove_cell(at);
            cx.touch(si, at);
            return Ok(());
        }
        None => Value::Empty,
    };
    cx.sheet_mut(si)?.set_cell(at, Cell { value, formula: None, style, py: None });
    cx.touch(si, at);
    Ok(())
}

/// Whether anything holds a cell of `grow`, the rows the table `ti` of `sheet` would grow into: as
/// for Resize Table, and no value either.
fn taken(sheet: &Sheet, ti: usize, grow: RangeRef) -> bool {
    sheet.tables.iter().enumerate().any(|(i, o)| i != ti && o.range.intersects(&grow))
        || sheet.merges.iter().any(|m| m.intersects(&grow))
        || sheet.pivots.iter().any(|pt| pt.last_range.unwrap_or_else(|| RangeRef::new(pt.anchor, pt.anchor)).intersects(&grow))
        || sheet.spill_ranges.values().any(|r| r.intersects(&grow))
        || sheet.cells.iter().any(|(_, x)| x.formula.as_ref().and_then(|f| f.array).is_some_and(|a| a.intersects(&grow)))
        || sheet.cells.iter_range(grow).any(|(_, x)| x.value != Value::Empty || x.formula.is_some() || x.py.is_some())
}
