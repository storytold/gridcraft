//! SQLite provider behind an application-owned file capability, never a workbook-chosen path.
use super::{AdoError, AdoResult, Data};
use rusqlite::{
    Connection, OpenFlags,
    hooks::{AuthAction, Authorization},
    limits::Limit,
    types::{Value, ValueRef},
};
use serde_json::{Value as Json, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};
use web_time::Instant;

#[derive(Clone, Debug)]
pub struct Capability {
    pub path: PathBuf,
    pub writable: bool,
    pub create: bool,
    memory: bool,
}
impl Capability {
    pub fn new(path: &str, writable: bool, create: bool) -> AdoResult<Self> {
        if path.is_empty() || path.len() > 4096 || path.contains('\0') {
            return Err(AdoError::new(5, "Invalid database path"));
        }
        if path == ":memory:" {
            return Ok(Self { path: path.into(), writable, create: true, memory: true });
        }
        // SQLite opens its own journal/sidecar paths. It cannot inherit the engine's pinned
        // directory handles, so confined automation may only use the in-memory provider.
        if crate::file_access::current().is_some() {
            return Err(AdoError::new(70, "File-backed ADO is unavailable during confined automation; use an in-memory database"));
        }
        let supplied = PathBuf::from(path);
        let actual = if supplied.exists() {
            supplied.canonicalize().map_err(|_| AdoError::new(70, "Cannot resolve the authorized database"))?
        } else if create && writable {
            let parent = supplied.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| std::path::Path::new("."));
            parent
                .canonicalize()
                .map_err(|_| AdoError::new(70, "Database directory does not exist"))?
                .join(supplied.file_name().ok_or_else(|| AdoError::new(5, "Invalid database filename"))?)
        } else {
            return Err(AdoError::new(53, "Authorized database does not exist"));
        };
        if actual.exists() && !actual.is_file() {
            return Err(AdoError::new(5, "Database must be a regular file"));
        }
        Ok(Self { path: actual, writable, create, memory: false })
    }
    pub fn accepts(&self, text: &str) -> AdoResult<()> {
        for (key, value) in connection_parts(text)? {
            match key.as_str() {
                "provider" if ["gridcraft.sqlite", "sqlite", "msdasql", "msdasql.1"].iter().any(|s| value.eq_ignore_ascii_case(s)) => {}
                "driver" if ["sqlite3 odbc driver", "sqlite odbc driver", "sqlite3", "sqlite"].iter().any(|s| value.eq_ignore_ascii_case(s)) => {}
                "database" | "data source" | "datasource" => {
                    let requested = if value == ":memory:" {
                        PathBuf::from(&value)
                    } else {
                        PathBuf::from(&value).canonicalize().unwrap_or_else(|_| PathBuf::from(&value))
                    };
                    if requested != self.path {
                        return Err(AdoError::new(70, "Connection string does not name the authorized database"));
                    }
                }
                "dsn" if value.eq_ignore_ascii_case("gridcraft") => {}
                _ => return Err(AdoError::new(3706, "Connection string option or provider is not supported by the SQLite adapter")),
            }
        }
        Ok(())
    }
}
fn connection_parts(text: &str) -> AdoResult<Vec<(String, String)>> {
    if text.len() > 4096 || text.contains('\0') {
        return Err(AdoError::new(5, "Invalid connection string"));
    }
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    if !text.contains('=') {
        return Ok(vec![("data source".into(), text.trim().into())]);
    }
    let mut out = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        rest = rest.trim_start_matches(';').trim_start();
        if rest.is_empty() {
            break;
        }
        let (key, tail) = rest.split_once('=').ok_or_else(|| AdoError::new(5, "Invalid connection string option"))?;
        if key.len() > 64 || out.len() >= 16 {
            return Err(AdoError::new(5, "Too many connection string options"));
        }
        let tail = tail.trim_start();
        let first = tail.chars().next();
        let (value, next) = if matches!(first, Some('{' | '\'' | '"')) {
            let close = if first == Some('{') { '}' } else { first.unwrap_or('"') };
            let body = tail.get(1..).ok_or_else(|| AdoError::new(5, "Invalid quoted connection option"))?;
            let end = body.find(close).ok_or_else(|| AdoError::new(5, "Unterminated connection option"))?;
            let after = body.get(end + 1..).ok_or_else(|| AdoError::new(5, "Invalid quoted connection option"))?.trim_start();
            if !after.is_empty() && !after.starts_with(';') {
                return Err(AdoError::new(5, "Invalid text after connection option"));
            }
            (body.get(..end).unwrap_or_default().trim().to_string(), after)
        } else {
            let (v, n) = tail.split_once(';').unwrap_or((tail, ""));
            (v.trim().to_string(), n)
        };
        if value.len() > 1024 {
            return Err(AdoError::new(5, "Connection option exceeds its limit"));
        }
        out.push((key.trim().to_ascii_lowercase(), value));
        rest = next;
    }
    Ok(out)
}

pub struct Database {
    db: Connection,
    internal: Arc<AtomicBool>,
    ticks: Arc<AtomicUsize>,
    deadline: Arc<AtomicU64>,
    origin: Instant,
    pub depth: usize,
    pub timeout: u32,
}
impl Database {
    pub fn open(cap: &Capability, text: &str) -> AdoResult<Self> {
        cap.accepts(text)?;
        if !cap.memory && crate::file_access::current().is_some() {
            return Err(AdoError::new(70, "File-backed ADO is unavailable during confined automation; use an in-memory database"));
        }
        let flags = if cap.writable {
            OpenFlags::SQLITE_OPEN_READ_WRITE | if cap.create { OpenFlags::SQLITE_OPEN_CREATE } else { OpenFlags::empty() }
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let mut db =
            if cap.memory { Connection::open_in_memory()? } else { Connection::open_with_flags(&cap.path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)? };
        db.busy_timeout(Duration::from_millis(200))?;
        db.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA foreign_keys=ON;")?;
        if cap.writable {
            let page_size: i64 = db.query_row("PRAGMA page_size", [], |r| r.get(0))?;
            let pages: i64 = db.query_row("PRAGMA page_count", [], |r| r.get(0))?;
            let limit = (64_i64 << 20).checked_div(page_size).unwrap_or(0).max(pages);
            db.pragma_update(None, "max_page_count", limit)?;
        }
        for (limit, max) in [
            (Limit::SQLITE_LIMIT_LENGTH, 1 << 20),
            (Limit::SQLITE_LIMIT_SQL_LENGTH, 65536),
            (Limit::SQLITE_LIMIT_COLUMN, 64),
            (Limit::SQLITE_LIMIT_EXPR_DEPTH, 64),
            (Limit::SQLITE_LIMIT_PARSER_DEPTH, 64),
            (Limit::SQLITE_LIMIT_VDBE_OP, 100_000),
            (Limit::SQLITE_LIMIT_VARIABLE_NUMBER, 256),
            (Limit::SQLITE_LIMIT_ATTACHED, 0),
            (Limit::SQLITE_LIMIT_WORKER_THREADS, 0),
            (Limit::SQLITE_LIMIT_SCHEMA, 4096),
            (Limit::SQLITE_LIMIT_COMPOUND_SELECT, 64),
        ] {
            db.set_limit(limit, max)?;
        }
        let internal = Arc::new(AtomicBool::new(false));
        let flag = internal.clone();
        let writable = cap.writable;
        db.authorizer(Some(move |ctx: rusqlite::hooks::AuthContext<'_>| {
            let allowed = match ctx.action {
                AuthAction::Attach { .. }
                | AuthAction::Detach { .. }
                | AuthAction::CreateVtable { .. }
                | AuthAction::DropVtable { .. }
                | AuthAction::Unknown { .. } => false,
                AuthAction::Transaction { .. } | AuthAction::Savepoint { .. } => flag.load(Ordering::Relaxed),
                AuthAction::Function { function_name } => {
                    !matches!(function_name.to_ascii_lowercase().as_str(), "load_extension" | "readfile" | "writefile" | "eval" | "fts3_tokenizer")
                }
                AuthAction::Pragma { pragma_name, pragma_value } => {
                    matches!(
                        pragma_name.to_ascii_lowercase().as_str(),
                        "table_info" | "table_xinfo" | "index_info" | "index_list" | "foreign_key_list"
                    ) || matches!(pragma_name.to_ascii_lowercase().as_str(), "foreign_keys" | "user_version") && (pragma_value.is_none() || writable)
                }
                AuthAction::Read { .. } | AuthAction::Select | AuthAction::Recursive => true,
                AuthAction::CreateIndex { .. }
                | AuthAction::CreateTable { .. }
                | AuthAction::CreateTempIndex { .. }
                | AuthAction::CreateTempTable { .. }
                | AuthAction::CreateTempView { .. }
                | AuthAction::CreateView { .. }
                | AuthAction::Delete { .. }
                | AuthAction::DropIndex { .. }
                | AuthAction::DropTable { .. }
                | AuthAction::DropTempIndex { .. }
                | AuthAction::DropTempTable { .. }
                | AuthAction::DropTempView { .. }
                | AuthAction::DropView { .. }
                | AuthAction::Insert { .. }
                | AuthAction::Update { .. }
                | AuthAction::AlterTable { .. }
                | AuthAction::Reindex { .. }
                | AuthAction::Analyze { .. } => writable,
                _ => false,
            };
            if allowed { Authorization::Allow } else { Authorization::Deny }
        }))?;
        let ticks = Arc::new(AtomicUsize::new(0));
        let count = ticks.clone();
        let deadline = Arc::new(AtomicU64::new(0));
        let end = deadline.clone();
        #[allow(clippy::disallowed_methods)] // This entire provider module is excluded from WASM.
        let origin = Instant::now();
        db.progress_handler(1000, Some(move || count.fetch_add(1, Ordering::Relaxed) >= 2000 || millis(origin) >= end.load(Ordering::Relaxed)))?;
        Ok(Self { db, internal, ticks, deadline, origin, depth: 0, timeout: 2 })
    }
    fn reset_budget(&self) {
        self.ticks.store(0, Ordering::Relaxed);
        self.deadline.store(millis(self.origin).saturating_add(u64::from(self.timeout) * 1000), Ordering::Relaxed);
    }
    fn internal_sql(&self, sql: &str) -> AdoResult<()> {
        self.reset_budget();
        self.internal.store(true, Ordering::Relaxed);
        let result = self.db.execute_batch(sql);
        self.internal.store(false, Ordering::Relaxed);
        result.map_err(AdoError::from)
    }
    pub fn begin(&mut self) -> AdoResult<usize> {
        if self.db.is_autocommit() {
            self.depth = 0;
        }
        if self.depth >= 8 {
            return Err(AdoError::new(3251, "Transaction nesting exceeds eight levels"));
        }
        self.internal_sql(&format!("SAVEPOINT gc_ado_user_{}", self.depth + 1))?;
        self.depth += 1;
        Ok(self.depth)
    }
    pub fn commit(&mut self) -> AdoResult<()> {
        if self.db.is_autocommit() {
            self.depth = 0;
        }
        if self.depth == 0 {
            return Err(AdoError::new(3246, "No active transaction"));
        }
        self.internal_sql(&format!("RELEASE gc_ado_user_{}", self.depth))?;
        self.depth -= 1;
        Ok(())
    }
    pub fn rollback(&mut self) -> AdoResult<()> {
        if self.db.is_autocommit() {
            self.depth = 0;
        }
        if self.depth == 0 {
            return Err(AdoError::new(3246, "No active transaction"));
        }
        self.internal_sql(&format!("ROLLBACK TO gc_ado_user_{}; RELEASE gc_ado_user_{}", self.depth, self.depth))?;
        self.depth -= 1;
        Ok(())
    }
    pub fn abort(&mut self) {
        if !self.db.is_autocommit() {
            let _ = self.internal_sql("ROLLBACK");
        }
        self.depth = 0;
    }
    pub fn execute(&mut self, sql: &str, params: &[(String, Json)], budget: usize, row_only: bool) -> AdoResult<Data> {
        single_statement(sql)?;
        self.internal_sql("SAVEPOINT gc_ado_statement")?;
        self.reset_budget();
        let result = self.query(sql, params, budget.min(4 << 20), row_only);
        match result {
            Ok(data) => {
                if let Err(e) = self.internal_sql("RELEASE gc_ado_statement") {
                    let _ = self.internal_sql("ROLLBACK TO gc_ado_statement; RELEASE gc_ado_statement");
                    if self.db.is_autocommit() {
                        self.depth = 0;
                    }
                    return Err(e);
                }
                Ok(data)
            }
            Err(e) => {
                let _ = self.internal_sql("ROLLBACK TO gc_ado_statement; RELEASE gc_ado_statement");
                if self.db.is_autocommit() {
                    self.depth = 0;
                }
                Err(e)
            }
        }
    }
    fn query(&self, sql: &str, params: &[(String, Json)], budget: usize, row_only: bool) -> AdoResult<Data> {
        let mut stmt = self.db.prepare(sql)?;
        if stmt.parameter_count() != params.len() {
            return Err(AdoError::new(3708, "SQL parameter count does not match the command"));
        }
        for i in 1..=stmt.parameter_count() {
            let named = stmt.parameter_name(i).and_then(|name| {
                params.iter().find(|(n, _)| {
                    !n.is_empty() && n.trim_start_matches(['@', ':', '$']).eq_ignore_ascii_case(name.trim_start_matches(['@', ':', '$']))
                })
            });
            let (_, v) = named.or_else(|| params.get(i - 1)).ok_or_else(|| AdoError::new(3708, "Missing SQL parameter"))?;
            let value = sql_value(v)?;
            stmt.raw_bind_parameter(i, value)?;
        }
        let columns = stmt
            .column_names()
            .map(|n| if n.len() <= 256 { Ok(n.to_string()) } else { Err(AdoError::new(7, "Column name exceeds 256 bytes")) })
            .collect::<AdoResult<Vec<_>>>()?;
        let readonly = stmt.readonly();
        if row_only && (!readonly || columns.is_empty()) {
            return Err(AdoError::new(3251, "Recordset.Open requires a read-only query"));
        }
        let mut rows = Vec::new();
        let mut bytes = columns.iter().map(|s| s.len().saturating_mul(6) + 32).sum::<usize>();
        if bytes > budget {
            return Err(AdoError::new(7, "Column metadata exceeds result budget"));
        }
        if columns.is_empty() {
            let affected = stmt.raw_execute()?;
            return Ok(Data { columns, rows, affected: i64::try_from(affected).map_err(|_| AdoError::new(6, "Row count overflow"))? });
        }
        let mut query = stmt.raw_query();
        while let Some(row) = query.next()? {
            if rows.len() >= 10_000 || rows.len().saturating_mul(columns.len()) >= 100_000 {
                return Err(AdoError::new(7, "Recordset exceeds its row/cell limit"));
            }
            let mut values = Vec::new();
            bytes = bytes.saturating_add(32);
            for i in 0..columns.len() {
                let v = match row.get_ref(i)? {
                    ValueRef::Null => Json::Null,
                    ValueRef::Integer(n) if n.unsigned_abs() <= 9_007_199_254_740_991 => json!(n),
                    ValueRef::Real(n) if n.is_finite() => json!(n),
                    ValueRef::Text(t) if t.len() <= 65536 => {
                        json!(std::str::from_utf8(t).map_err(|_| AdoError::new(13, "Database text is not UTF-8"))?)
                    }
                    _ => return Err(AdoError::new(13, "Unsupported BLOB, oversized value or non-exact/non-finite number")),
                };
                bytes = bytes.saturating_add(v.as_str().map(|s| s.len().saturating_mul(6)).unwrap_or(0) + 32);
                if bytes > budget {
                    return Err(AdoError::new(7, "Recordset exceeds its available memory budget"));
                }
                values.push(v);
            }
            rows.push(values);
        }
        Ok(Data {
            columns,
            rows,
            affected: if readonly { -1 } else { i64::try_from(self.db.changes()).map_err(|_| AdoError::new(6, "Row count overflow"))? },
        })
    }
}
fn millis(origin: Instant) -> u64 {
    u64::try_from(origin.elapsed().as_millis()).unwrap_or(u64::MAX)
}
fn sql_value(v: &Json) -> AdoResult<Value> {
    Ok(match v {
        Json::Null => Value::Null,
        Json::Bool(v) => Value::Integer(i64::from(*v)),
        Json::Number(n) if n.as_i64().is_some_and(|v| v.unsigned_abs() <= 9_007_199_254_740_991) => {
            Value::Integer(n.as_i64().ok_or_else(|| AdoError::new(13, "Invalid integer"))?)
        }
        Json::Number(n) => Value::Real(
            n.as_f64()
                .filter(|n| n.is_finite() && n.abs() <= 9_007_199_254_740_991.)
                .ok_or_else(|| AdoError::new(6, "SQL number exceeds exact supported range"))?,
        ),
        Json::String(s) if s.len() <= 65536 => Value::Text(s.clone()),
        _ => return Err(AdoError::new(13, "SQL parameters must be bounded scalar values")),
    })
}
fn single_statement(sql: &str) -> AdoResult<()> {
    if sql.is_empty() || sql.len() > 65536 || sql.contains('\0') {
        return Err(AdoError::new(5, "SQL must contain one statement of at most 64 KiB"));
    }
    let mut chars = sql.chars().peekable();
    let mut quote = None;
    let mut ended = false;
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            if c == q {
                if chars.peek() == Some(&q) {
                    chars.next();
                } else {
                    quote = None;
                }
            }
            continue;
        }
        if c == '-' && chars.peek() == Some(&'-') {
            chars.next();
            for c in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
            continue;
        }
        if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut prev = ' ';
            for c in chars.by_ref() {
                if prev == '*' && c == '/' {
                    break;
                }
                prev = c;
            }
            continue;
        }
        if ended && !c.is_whitespace() {
            return Err(AdoError::new(5, "Multiple SQL statements are not supported"));
        }
        match c {
            '\'' | '"' | '`' => quote = Some(c),
            '[' => quote = Some(']'),
            ';' => ended = true,
            _ => {}
        }
    }
    Ok(())
}
