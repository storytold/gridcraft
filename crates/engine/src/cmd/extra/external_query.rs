//! `data.fromExternalQuery`: the rows of an M query, evaluated by a separate program the person
//! installed, written on a sheet.
//!
//! The program is the one [`PROGRAM_VAR`] names, by its full path. Nothing else can choose it: not
//! a workbook, not a macro (`macros::policy` denies the command), not a parameter. Without the
//! variable the command does nothing and says so.
//!
//! The query goes to the program's standard input and its answer comes back as JSON on its standard
//! output, in the shape of `bicraft-cli run --file -` (<https://github.com/digorpeptra/BIcraft>,
//! `query.preview` in its `docs/mcp.md`). The query reads files only under `folder`, which must be
//! inside the automation read root when one is in force. Without `folder` it reads no file, and it
//! never reads a network source: the program allows those only when asked, and it isn't.

use gridcraft_core::{CellRef, DateSystem, MAX_COLS, RangeRef, Value, date};
use gridcraft_model::{Cell, NumFmt, Workbook};
use serde_json::{Value as Json, json};

use super::data::{MAX_IMPORT_CELLS, new_sheet, paste_target, pasted, too_many_cells, write_parsed};
use crate::cmd::{bad, str_param};
use crate::{EngineError, Result, Session};

/// The environment variable that names the program, by its full path.
pub const PROGRAM_VAR: &str = "GRIDCRAFT_QUERY_PROGRAM";
const ID: &str = "data.fromExternalQuery";
/// The most rows the program gives in one answer.
const MAX_ROWS: u64 = 10_000;
/// The most bytes of an answer read.
const MAX_ANSWER: u64 = 256 << 20;
/// How long the program is asked to work, and how long it is waited for before it is stopped.
const WORK: std::time::Duration = std::time::Duration::from_secs(60);
const WAIT: std::time::Duration = std::time::Duration::from_secs(70);

fn failed(msg: impl Into<String>) -> EngineError {
    EngineError::Other(msg.into())
}

pub(super) fn from_external_query(s: &mut Session, p: &Json) -> Result<Json> {
    #[cfg(test)]
    let named = tests::PROGRAM.with(|p| p.borrow().clone()).or_else(|| std::env::var_os(PROGRAM_VAR));
    #[cfg(not(test))]
    let named = std::env::var_os(PROGRAM_VAR);
    let Some(program) = named.filter(|v| !v.is_empty()) else {
        return Err(failed(format!("No query program is set: put the full path of bicraft-cli in the {PROGRAM_VAR} environment variable.")));
    };
    import(s, p, std::path::Path::new(&program))
}

fn import(s: &mut Session, p: &Json, program: &std::path::Path) -> Result<Json> {
    if !program.is_absolute() {
        return Err(failed(format!("{PROGRAM_VAR} must be the full path of the program, not `{}`.", program.display())));
    }
    let query = str_param(p, "query").filter(|q| !q.trim().is_empty()).ok_or_else(|| bad(ID, "missing `query`: the M text"))?;
    let limit = match p.get("limit") {
        None | Some(Json::Null) => None,
        Some(v) => Some(
            v.as_u64().filter(|n| (1..=MAX_ROWS).contains(n)).ok_or_else(|| bad(ID, format!("`limit` is a number of rows from 1 to {MAX_ROWS}")))?,
        ),
    };
    let at = paste_target(s, p)?;
    let mut params = json!({
        "expression": query,
        "limit": limit.unwrap_or(MAX_ROWS),
        "scalar": true,
        "explain": true,
        "timeout_ms": u64::try_from(WORK.as_millis()).unwrap_or(u64::MAX),
    });
    if let Some(folder) = str_param(p, "folder") {
        crate::file_access::check_read(folder).map_err(EngineError::Other)?;
        // The folder its links lead to is checked and given, not the links: they can change
        // meanwhile. Not on Windows, where that path takes the `\\?\` form, which not every program reads.
        let path = if cfg!(windows) { std::path::absolute(folder) } else { std::fs::canonicalize(folder) };
        let path = path.map_err(|e| failed(format!("Can't open the folder `{folder}`: {e}")))?;
        if !path.is_dir() {
            return Err(failed(format!("`{folder}` isn't a folder.")));
        }
        let folder = path.to_str().ok_or_else(|| failed("The folder's name isn't valid Unicode."))?;
        crate::file_access::check_read(folder).map_err(EngineError::Other)?;
        params["data_root"] = json!(folder);
    }
    let answer = ask(program, &json!([{"command": "query.preview", "params": params}]))?;
    let (wb, src, told) = read_answer(&answer, s.doc()?.wb.date_system, limit)?;
    let mut out = if let Some((sheet, cell)) = at {
        let range = write_parsed(s, sheet, cell, &wb, src)?;
        pasted(s, sheet, range)?
    } else {
        s.grouped("From Query in Another Program", |s| {
            let name = new_sheet(s, p)?;
            let sheet = s.doc()?.wb.active_sheet();
            let range = write_parsed(s, sheet, CellRef::new(0, 0), &wb, src)?;
            let book = &s.doc()?.wb;
            let taken = |n: &String| book.table(n).is_some() || book.names.iter().any(|d| d.name.eq_ignore_ascii_case(n));
            let table = (1..u32::MAX).map(|n| format!("Table{n}")).find(|n| !taken(n));
            s.execute("insert.table", json!({"range": range.a1(), "header": true, "name": table}))?;
            s.execute("home.autofitColumnWidth", json!({"cols": RangeRef::cols(0, src.width().saturating_sub(1)).a1()}))?;
            Ok(json!({"sheet": name, "rows": src.height(), "cols": src.width()}))
        })?
    };
    out["truncated"] = json!(told.truncated);
    out["errors"] = json!(told.errors);
    Ok(out)
}

/// Runs `program`, gives it `commands` and returns what it answers. It is stopped after [`WAIT`].
fn ask(program: &std::path::Path, commands: &Json) -> Result<Json> {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};

    let mut child = Command::new(program)
        .args(["run", "--file", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| failed(format!("Can't start the query program `{}`: {e}", program.display())))?;
    // Each pipe has its thread, so that neither side waits for the other with a full pipe.
    let input = commands.to_string();
    if let Some(mut stdin) = child.stdin.take() {
        // A program that ends without reading closes the pipe: its answer says more than that.
        std::thread::spawn(move || drop(stdin.write_all(input.as_bytes())));
    }
    let (done, answer) = std::sync::mpsc::channel();
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = stdout.take(MAX_ANSWER + 1).read_to_end(&mut bytes).map(|_| bytes);
            drop(done.send(read));
        });
    }
    let read = answer.recv_timeout(WAIT);
    // It has said all it had to say, or it is late.
    drop(child.kill());
    drop(child.wait());
    let bytes = match read {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => return Err(failed(format!("Can't read what the query program answers: {e}"))),
        Err(_) => return Err(failed(format!("The query program was stopped: no answer after {} seconds.", WAIT.as_secs()))),
    };
    if bytes.len() as u64 > MAX_ANSWER {
        return Err(too_many_cells());
    }
    serde_json::from_slice(&bytes).map_err(|_| failed("The query program didn't answer as expected. Is it bicraft-cli, 0.16 or later?"))
}

/// What the answer says beside the rows.
#[derive(Debug, Default)]
struct Told {
    truncated: bool,
    /// The columns with error values, which come as blank cells: `{column, count, message}`.
    errors: Vec<Json>,
}

/// The rows of `answer` on the first sheet of a workbook, under their column names. Without a
/// `limit`, an answer cut at [`MAX_ROWS`] is refused, as nobody asked for a part.
fn read_answer(answer: &Json, dates: DateSystem, limit: Option<u64>) -> Result<(Workbook, RangeRef, Told)> {
    if let Some(e) = answer.get("error").and_then(Json::as_str) {
        return Err(failed(format!("The query program says: {e}")));
    }
    let table = &answer["results"][0];
    if let Some(e) = table["error"]["message"].as_str() {
        return Err(failed(format!("The query program says: {e}")));
    }
    let (Some(columns), Some(rows)) = (table["columns"].as_array(), table["rows"].as_array()) else {
        return Err(failed("The query program didn't answer with a table."));
    };
    let truncated = table["truncated"].as_bool().unwrap_or(false);
    let most = limit.unwrap_or(MAX_ROWS);
    if u64::try_from(rows.len()).unwrap_or(u64::MAX) > most {
        return Err(failed(format!("The query program answered more rows than the {most} it was asked for.")));
    }
    if truncated && limit.is_none() {
        return Err(failed(format!("The query gives more than {MAX_ROWS} rows. Keep fewer in the query, or pass `limit` for the first ones.")));
    }
    let (Ok(height), Ok(width)) = (u32::try_from(rows.len().saturating_add(1)), u32::try_from(columns.len())) else {
        return Err(too_many_cells());
    };
    if width == 0 {
        return Err(failed("The query gives a table without columns."));
    }
    if width > MAX_COLS || height > gridcraft_core::MAX_ROWS || u64::from(height) * u64::from(width) > MAX_IMPORT_CELLS {
        return Err(too_many_cells());
    }
    let mut wb = Workbook::new();
    let mut put = |row: u32, col: u32, (value, format): (Value, &str)| {
        if value == Value::Empty {
            return;
        }
        let style =
            if format == "General" { Default::default() } else { wb.styles.derive(Default::default(), |st| st.num_fmt = NumFmt::new(format)) };
        if let Some(sheet) = wb.sheet_mut(0) {
            sheet.set_cell(CellRef::new(row, col), Cell { value, formula: None, style, py: None });
        }
    };
    let mut kinds = Vec::with_capacity(columns.len());
    for (column, i) in columns.iter().zip(0u32..) {
        put(0, i, (Value::Text(column["name"].as_str().unwrap_or_default().into()), "General"));
        kinds.push(column["date_kind"].as_str().unwrap_or_default());
    }
    for (row, r) in rows.iter().zip(1u32..) {
        let cells = row.as_array().map(Vec::as_slice).unwrap_or_default();
        for ((cell, kind), c) in cells.iter().zip(&kinds).zip(0u32..) {
            put(r, c, value_of(cell, kind, dates));
        }
    }
    let errors = table["errors"].as_array().map(Vec::as_slice).unwrap_or_default();
    let errors = errors.iter().map(|e| json!({"column": e["column"], "count": e["count"], "message": e["context"]["message"]})).collect();
    Ok((wb, RangeRef::new(CellRef::new(0, 0), CellRef::new(height - 1, width - 1)), Told { truncated, errors }))
}

/// A value of the answer and its number format. Text stays text, whatever it looks like: a value
/// that starts with `=` is no formula and `001` no number.
fn value_of(v: &Json, kind: &str, dates: DateSystem) -> (Value, &'static str) {
    match v {
        Json::Null => (Value::Empty, "General"),
        Json::Bool(b) => (Value::Bool(*b), "General"),
        Json::Number(n) => (n.as_f64().map_or(Value::Empty, Value::number), if kind == "duration" { "[h]:mm:ss" } else { "General" }),
        Json::String(t) => {
            let read = match kind {
                "date" => date_serial(t, dates).map(|s| (s, "yyyy-mm-dd")),
                "datetime" => date_serial(t, dates).map(|s| (s, "yyyy-mm-dd hh:mm:ss")),
                "datetimezone" => date_serial(without_zone(t), dates).map(|s| (s, "yyyy-mm-dd hh:mm:ss")),
                "time" => time_of_day(t).map(|s| (s, "hh:mm:ss")),
                _ => None,
            };
            // What a sheet can't hold as a date, such as one before 1900, stays as it is written.
            read.map_or_else(|| (Value::Text(t.as_str().into()), "General"), |(s, f)| (Value::number(s), f))
        }
        other => (Value::Text(other.to_string().into()), "General"),
    }
}

/// `2026-01-02` or `2026-01-02T03:04:05.5` as a serial.
fn date_serial(t: &str, dates: DateSystem) -> Option<f64> {
    let (day, time) = t.split_once('T').unwrap_or((t, ""));
    let mut parts = day.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    let serial = date::serial_from_ymd(dates, y, m, d).filter(|_| parts.next().is_none() && y >= 1900)?;
    Some(serial + if time.is_empty() { 0.0 } else { day_part(time)? })
}

/// `2026-01-02T03:04:05+02:00` or `…Z` without its zone: a sheet has none, so the date and time
/// stay those written, as removing the zone does in M.
fn without_zone(t: &str) -> &str {
    let time = t.find('T').map_or(t.len(), |i| i + 1);
    match t.get(time..).and_then(|rest| rest.find(['Z', '+', '-'])) {
        Some(i) => t.get(..time + i).unwrap_or(t),
        None => t,
    }
}

/// `06:00:00` as a part of a day. `bicraft-cli` writes it on the first day M counts from, and
/// midnight as that day alone.
fn time_of_day(t: &str) -> Option<f64> {
    match t.split_once('T') {
        Some((_, time)) => day_part(time),
        None if t.contains(':') => day_part(t),
        None => (t == "1899-12-30").then_some(0.0),
    }
}

/// `03:04:05.5` as a part of a day.
fn day_part(t: &str) -> Option<f64> {
    let mut parts = t.split(':').map(|p| p.parse::<f64>().ok());
    let (h, m, s) = (parts.next()??, parts.next()??, parts.next()??);
    Some((h * 3600.0 + m * 60.0 + s) / 86_400.0)
}

#[cfg(test)]
mod tests;
