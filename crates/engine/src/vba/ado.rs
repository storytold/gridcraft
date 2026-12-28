//! Bounded native ADO compatibility. This is a SQLite provider, not general Windows COM.
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};
mod objects;
mod sqlite;
pub use sqlite::Capability;

#[derive(Clone, Debug)]
pub struct AdoError {
    pub number: i32,
    pub message: String,
}
pub type AdoResult<T> = std::result::Result<T, AdoError>;
impl AdoError {
    pub fn new(number: i32, message: impl Into<String>) -> Self {
        Self { number, message: message.into() }
    }
}
impl From<rusqlite::Error> for AdoError {
    fn from(e: rusqlite::Error) -> Self {
        Self::new(-2_147_217_900, format!("SQLite: {e}"))
    }
}
#[derive(Clone, Debug, Default)]
pub struct Data {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Json>>,
    pub affected: i64,
}
impl Data {
    fn bytes(&self) -> usize {
        self.columns.iter().map(|s| s.len().saturating_mul(6) + 32).sum::<usize>()
            + self.rows.iter().map(|r| 32 + r.iter().map(scalar_bytes).sum::<usize>()).sum::<usize>()
    }
}
fn scalar_bytes(v: &Json) -> usize {
    v.as_str().map(|s| s.len().saturating_mul(6)).unwrap_or(0) + 32
}

pub struct Connection {
    db: Option<sqlite::Database>,
    text: String,
    cursor: i32,
    timeout: u32,
    mode: i32,
    error: Option<AdoError>,
}
impl Default for Connection {
    fn default() -> Self {
        Self { db: None, text: String::new(), cursor: 2, timeout: 2, mode: 0, error: None }
    }
}
#[derive(Clone, Default)]
pub struct Recordset {
    data: Data,
    open: bool,
    position: i64,
    connection: Option<u64>,
    cursor: i32,
    location: i32,
    source: String,
}
#[derive(Clone)]
pub struct Parameter {
    name: String,
    ty: i32,
    direction: i32,
    size: usize,
    value: Json,
}
impl Default for Parameter {
    fn default() -> Self {
        Self { name: String::new(), ty: 12, direction: 1, size: 0, value: Json::Null }
    }
}
#[derive(Clone)]
pub struct Command {
    connection: Option<u64>,
    text: String,
    ty: i32,
    parameters: Vec<u64>,
    timeout: u32,
}
impl Default for Command {
    fn default() -> Self {
        Self { connection: None, text: String::new(), ty: 1, parameters: Vec::new(), timeout: 2 }
    }
}
pub enum Object {
    Connection(Connection),
    Recordset(Recordset),
    Command(Command),
    Parameter(Parameter),
}
impl Object {
    fn kind(&self) -> &'static str {
        match self {
            Self::Connection(_) => "connection",
            Self::Recordset(_) => "recordset",
            Self::Command(_) => "command",
            Self::Parameter(_) => "parameter",
        }
    }
    fn bytes(&self) -> usize {
        256 + match self {
            Self::Connection(c) => c.text.len() + c.error.as_ref().map(|e| e.message.len()).unwrap_or(0),
            Self::Recordset(r) => r.source.len() + r.data.bytes(),
            Self::Command(c) => c.text.len() + c.parameters.len() * 16,
            Self::Parameter(p) => p.name.len() + scalar_bytes(&p.value),
        }
    }
    fn edges(&self) -> Vec<u64> {
        match self {
            Self::Recordset(r) => r.connection.into_iter().collect(),
            Self::Command(c) => c.connection.into_iter().chain(c.parameters.iter().copied()).collect(),
            _ => Vec::new(),
        }
    }
}
#[derive(Default)]
pub struct Doc {
    pub cap: Option<Capability>,
    objects: BTreeMap<u64, Object>,
    reserved: usize,
    held: usize,
}
#[derive(Default)]
pub struct State {
    docs: BTreeMap<u64, Doc>,
    next: u64,
}
#[derive(Clone, Debug)]
struct Handle {
    id: u64,
    kind: String,
    index: Option<usize>,
}
impl Handle {
    fn parse(v: &Json) -> AdoResult<Self> {
        let h = v.get("ref").ok_or_else(|| AdoError::new(424, "ADO object required"))?;
        let id = h.get("id").and_then(Json::as_u64).filter(|id| *id > 0).ok_or_else(|| AdoError::new(91, "Invalid ADO handle"))?;
        let kind = h
            .get("kind")
            .and_then(Json::as_str)
            .filter(|k| matches!(*k, "connection" | "recordset" | "command" | "parameter" | "fields" | "field" | "parameters" | "errors" | "error"))
            .ok_or_else(|| AdoError::new(91, "Invalid ADO type"))?
            .to_string();
        let index = match h.get("index") {
            None | Some(Json::Null) => None,
            Some(n) => {
                Some(n.as_u64().and_then(|v| usize::try_from(v).ok()).filter(|i| *i < 100_000).ok_or_else(|| AdoError::new(9, "Invalid ADO index"))?)
            }
        };
        Ok(Self { id, kind, index })
    }
}
fn reference(id: u64, kind: &str, index: Option<usize>) -> Json {
    json!({"ref":{"id":id,"kind":kind,"index":index}})
}
fn empty() -> Json {
    json!({"empty":true})
}
fn nothing() -> Json {
    json!({"nothing":true})
}
fn missing(v: &Json) -> bool {
    v.get("missing") == Some(&json!(true))
}
fn arg(args: &[Json], i: usize) -> Option<&Json> {
    args.get(i).filter(|v| !missing(v))
}
fn integer(v: &Json) -> AdoResult<i64> {
    v.as_i64()
        .or_else(|| v.as_f64().filter(|n| n.is_finite() && n.fract() == 0. && n.abs() <= 9_007_199_254_740_991.).map(|n| n as i64))
        .ok_or_else(|| AdoError::new(13, "Integer argument required"))
}
fn string(v: &Json, max: usize) -> AdoResult<String> {
    v.as_str().filter(|s| s.len() <= max && !s.contains('\0')).map(str::to_string).ok_or_else(|| AdoError::new(13, "Bounded text argument required"))
}
fn unsupported() -> AdoError {
    AdoError::new(3251, "This operation is not supported by the native SQLite ADO subset")
}
#[derive(Clone, Copy)]
struct Access<'a> {
    op: &'a str,
    member: &'a str,
    args: &'a [Json],
    value: &'a Json,
}
struct Reply {
    value: Json,
    out: Vec<(usize, Json)>,
}
impl From<Json> for Reply {
    fn from(value: Json) -> Self {
        Self { value, out: Vec::new() }
    }
}
impl State {
    pub fn configure(&mut self, doc: u64, cap: Option<Capability>) {
        self.docs.insert(doc, Doc { cap, ..Default::default() });
    }
    pub fn reset(&mut self, doc: u64) {
        if let Some(d) = self.docs.get_mut(&doc) {
            d.objects.clear();
        }
    }
    pub fn close(&mut self, doc: u64) {
        self.docs.remove(&doc);
    }
    pub fn status(&self, doc: u64) -> Json {
        let d = self.docs.get(&doc);
        let cap = d.and_then(|d| d.cap.as_ref());
        json!({"configured":cap.is_some(),"provider":"GridCraft.SQLite","path":cap.map(|c|c.path.to_string_lossy()),"writable":cap.is_some_and(|c|c.writable),"objects":d.map(|d|d.objects.len()).unwrap_or(0)})
    }
    pub fn abort(&mut self, doc: u64) {
        if let Some(d) = self.docs.get_mut(&doc) {
            for obj in d.objects.values_mut() {
                if let Object::Connection(c) = obj
                    && let Some(db) = &mut c.db
                {
                    db.abort();
                }
            }
        }
    }
    pub fn collect(&mut self, doc: u64, state: &Json) {
        let Some(d) = self.docs.get_mut(&doc) else { return };
        let mut live = BTreeSet::new();
        let mut stack = vec![(state, 0usize)];
        let mut count = 0;
        while let Some((v, depth)) = stack.pop() {
            count += 1;
            if count > 100_000 || depth > 64 {
                return;
            }
            match v {
                Json::Array(a) => {
                    if a.first().and_then(Json::as_str) == Some("ado")
                        && let Some(id) = a.get(1).and_then(Json::as_u64)
                    {
                        live.insert(id);
                    }
                    for v in a {
                        stack.push((v, depth + 1));
                    }
                }
                Json::Object(o) => {
                    for v in o.values() {
                        stack.push((v, depth + 1));
                    }
                }
                _ => {}
            }
        }
        let mut todo: Vec<u64> = live.iter().copied().collect();
        while let Some(id) = todo.pop() {
            if let Some(o) = d.objects.get(&id) {
                for next in o.edges() {
                    if live.insert(next) {
                        todo.push(next);
                    }
                }
            }
        }
        d.objects.retain(|id, _| live.contains(id));
    }
    pub fn call(&mut self, doc: u64, p: &Json) -> Json {
        match self.request(doc, p) {
            Ok(r) => json!({"value":r.value,"out":r.out.into_iter().map(|(index,value)|json!({"index":index,"value":value})).collect::<Vec<_>>()}),
            Err(e) => json!({"error":{"number":e.number,"message":e.message}}),
        }
    }
    fn request(&mut self, doc: u64, p: &Json) -> AdoResult<Reply> {
        if serde_json::to_vec(p).map_err(|_| AdoError::new(5, "Invalid ADO request"))?.len() > 1 << 20 {
            return Err(AdoError::new(7, "ADO request exceeds 1 MiB"));
        }
        let d = self.docs.entry(doc).or_default();
        if p.get("op").and_then(Json::as_str) == Some("create") {
            let kind = p.get("kind").and_then(Json::as_str).unwrap_or("");
            let object = match kind {
                "connection" => Object::Connection(Connection::default()),
                "recordset" => Object::Recordset(Recordset { cursor: 0, location: 2, ..Default::default() }),
                "command" => Object::Command(Command::default()),
                "parameter" => Object::Parameter(Parameter::default()),
                _ => return Err(AdoError::new(429, "Unsupported automation class")),
            };
            return d.alloc(&mut self.next, object).map(Reply::from);
        }
        let handle = Handle::parse(p.get("object").ok_or_else(|| AdoError::new(424, "ADO object required"))?)?;
        let mut object = d.objects.remove(&handle.id).ok_or_else(|| AdoError::new(91, "ADO object has expired or belongs to another document"))?;
        let member = p.get("member").and_then(Json::as_str).unwrap_or("").to_ascii_lowercase();
        let args = p.get("args").and_then(Json::as_array).filter(|a| a.len() <= 8).map(Vec::as_slice).unwrap_or(&[]);
        let op = p.get("op").and_then(Json::as_str).unwrap_or("member");
        let value = p.get("value").unwrap_or(&Json::Null);
        let saved = match &object {
            Object::Recordset(v) => Some(Object::Recordset(v.clone())),
            Object::Command(v) => Some(Object::Command(v.clone())),
            Object::Parameter(v) => Some(Object::Parameter(v.clone())),
            _ => None,
        };
        d.reserved = object.bytes();
        d.held = 1;
        let mut result = d.dispatch(&mut self.next, &handle, &mut object, Access { op, member: &member, args, value });
        d.reserved = 0;
        d.held = 0;
        if d.bytes().saturating_add(object.bytes()) > 8 << 20 {
            result = Err(AdoError::new(7, "ADO object state exceeds 8 MiB"));
        }
        if result.is_err()
            && let Some(saved) = saved
        {
            object = saved;
        }
        if let Err(e) = &result
            && let Object::Connection(c) = &mut object
        {
            c.error = Some(e.clone());
        }
        d.objects.insert(handle.id, object);
        result
    }
}
impl Doc {
    fn bytes(&self) -> usize {
        self.objects.values().map(Object::bytes).sum::<usize>().saturating_add(self.reserved)
    }
    fn alloc(&mut self, next: &mut u64, object: Object) -> AdoResult<Json> {
        if self.objects.len().saturating_add(self.held) >= 128 || self.bytes().saturating_add(object.bytes()) > 8 << 20 {
            return Err(AdoError::new(7, "ADO object budget exceeded"));
        }
        *next = next.checked_add(1).ok_or_else(|| AdoError::new(7, "ADO handle limit reached"))?;
        let result = reference(*next, object.kind(), None);
        self.objects.insert(*next, object);
        Ok(result)
    }
    fn result_budget(&self, source: &str, allocate: bool) -> AdoResult<usize> {
        if allocate && self.objects.len().saturating_add(self.held) >= 128 {
            return Err(AdoError::new(7, "ADO object limit exceeded"));
        }
        (8_usize << 20)
            .checked_sub(self.bytes().saturating_add(source.len()).saturating_add(1024))
            .filter(|n| *n >= 1024)
            .ok_or_else(|| AdoError::new(7, "ADO result budget exhausted"))
    }
    fn run_sql(&mut self, conn: u64, sql: &str, params: &[(String, Json)], timeout: u32, budget: usize, row_only: bool) -> AdoResult<Data> {
        let c = self
            .objects
            .get_mut(&conn)
            .and_then(|o| if let Object::Connection(c) = o { Some(c) } else { None })
            .ok_or_else(|| AdoError::new(3709, "ActiveConnection must be an open connection"))?;
        let db = c.db.as_mut().ok_or_else(|| AdoError::new(3704, "Connection is closed"))?;
        let saved = std::mem::replace(&mut db.timeout, timeout);
        let result = db.execute(sql, params, budget, row_only);
        db.timeout = saved;
        if let Err(e) = &result {
            c.error = Some(e.clone());
        }
        result
    }
    fn recordset(&mut self, next: &mut u64, data: Data, conn: u64, cursor: i32, source: String) -> AdoResult<Json> {
        self.alloc(next, Object::Recordset(Recordset { data, open: true, position: 0, connection: Some(conn), cursor, location: 2, source }))
    }
}

#[cfg(test)]
mod tests;
