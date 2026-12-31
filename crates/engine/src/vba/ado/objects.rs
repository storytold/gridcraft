use super::{
    Access, AdoError, AdoResult, Command, Connection, Data, Doc, Handle, Json, Object, Parameter, Recordset, Reply, arg, empty, integer, json,
    missing, nothing, reference, sqlite, string, unsupported,
};

fn require_open(r: &Recordset) -> AdoResult<()> {
    if r.open { Ok(()) } else { Err(AdoError::new(3704, "Recordset is closed")) }
}
fn current(r: &Recordset) -> AdoResult<&[Json]> {
    require_open(r)?;
    usize::try_from(r.position).ok().and_then(|i| r.data.rows.get(i)).map(Vec::as_slice).ok_or_else(|| AdoError::new(3021, "No current record"))
}
fn lookup(names: impl Iterator<Item = String>, v: &Json) -> AdoResult<usize> {
    let names: Vec<_> = names.collect();
    if let Some(s) = v.as_str() {
        names.iter().position(|n| n.eq_ignore_ascii_case(s)).ok_or_else(|| AdoError::new(3265, "Item not found in collection"))
    } else {
        usize::try_from(integer(v)?).ok().filter(|i| *i < names.len()).ok_or_else(|| AdoError::new(3265, "Collection index out of bounds"))
    }
}
fn option(v: Option<&Json>, default: i32) -> AdoResult<i32> {
    v.map(integer).transpose()?.map(i32::try_from).transpose().map_err(|_| AdoError::new(6, "Option overflow")).map(|v| v.unwrap_or(default))
}
fn timeout(v: &Json) -> AdoResult<u32> {
    u32::try_from(integer(v)?)
        .ok()
        .filter(|n| *n > 0 && *n <= 300)
        .map(|n| n.min(2))
        .ok_or_else(|| AdoError::new(5, "Timeout must be positive; the provider caps it at two seconds"))
}
fn connection_ref(v: &Json) -> AdoResult<Option<u64>> {
    if v.is_null() || v.get("nothing") == Some(&json!(true)) {
        Ok(None)
    } else {
        let h = Handle::parse(v)?;
        if h.kind == "connection" && h.index.is_none() { Ok(Some(h.id)) } else { Err(AdoError::new(13, "Connection object required")) }
    }
}
fn command_sql(source: &str, ty: i32) -> AdoResult<String> {
    match ty {
        1 | 8 => Ok(source.into()),
        2 if !source.is_empty() && source.len() <= 256 => Ok(format!("SELECT * FROM \"{}\"", source.replace('"', "\"\""))),
        _ => Err(unsupported()),
    }
}
impl Doc {
    pub(super) fn dispatch(&mut self, next: &mut u64, h: &Handle, o: &mut Object, access: Access<'_>) -> AdoResult<Reply> {
        let Access { op, member: m, args, value: v } = access;
        if args.len() > 5 {
            return Err(AdoError::new(450, "Too many ADO arguments"));
        }
        let value = match o {
            Object::Connection(c) if matches!(h.kind.as_str(), "connection" | "errors" | "error") => {
                return self.connection(next, h, c, access);
            }
            Object::Recordset(r) if matches!(h.kind.as_str(), "recordset" | "fields" | "field") => return self.recordset_call(h, r, op, m, args, v),
            Object::Command(c) if matches!(h.kind.as_str(), "command" | "parameters") => return self.command(next, h, c, access),
            Object::Parameter(p) if h.kind == "parameter" => Self::parameter(p, op, m, v)?,
            _ => return Err(AdoError::new(91, "ADO handle type does not match its owner")),
        };
        Ok(value.into())
    }
    fn connection(&mut self, next: &mut u64, h: &Handle, c: &mut Connection, access: Access<'_>) -> AdoResult<Reply> {
        let Access { op, member: m, args, value: v } = access;
        if h.kind == "errors" {
            return Ok(match (op, m) {
                ("items", _) => json!([c.error.as_ref().map(|_| reference(h.id, "error", Some(0)))].into_iter().flatten().collect::<Vec<_>>()),
                (_, "count") => json!(usize::from(c.error.is_some())),
                (_, "clear") => {
                    c.error = None;
                    empty()
                }
                (_, "item") if arg(args, 0).map(integer).transpose()? == Some(0) && c.error.is_some() => reference(h.id, "error", Some(0)),
                _ => return Err(AdoError::new(3265, "Error item not found")),
            }
            .into());
        }
        if h.kind == "error" {
            let e = c.error.as_ref().filter(|_| h.index == Some(0)).ok_or_else(|| AdoError::new(3265, "Error item no longer exists"))?;
            return Ok(match m {
                "number" => json!(e.number),
                "description" => json!(e.message),
                "source" => json!("GridCraft.SQLite"),
                "sqlstate" => json!("HY000"),
                _ => return Err(unsupported()),
            }
            .into());
        }
        if op == "set" {
            match m {
                "connectionstring" if c.db.is_none() => c.text = string(v, 4096)?,
                "cursorlocation" if c.db.is_none() => {
                    let n = integer(v)?;
                    if !matches!(n, 2 | 3) {
                        return Err(unsupported());
                    }
                    c.cursor = n as i32;
                }
                "commandtimeout" | "connectiontimeout" => {
                    c.timeout = timeout(v)?;
                    if let Some(db) = &mut c.db {
                        db.timeout = c.timeout;
                    }
                }
                "mode" if c.db.is_none() => {
                    let n = integer(v)?;
                    if !matches!(n, 0 | 1 | 3) {
                        return Err(unsupported());
                    }
                    c.mode = n as i32;
                }
                _ => return Err(unsupported()),
            }
            return Ok(empty().into());
        }
        let value = match m {
            "state" => json!(usize::from(c.db.is_some())),
            "connectionstring" => json!(c.text),
            "provider" => json!("GridCraft.SQLite"),
            "version" => json!("GridCraft.ADO.SQLite/1"),
            "commandtimeout" | "connectiontimeout" => json!(c.timeout),
            "cursorlocation" => json!(c.cursor),
            "mode" => json!(c.mode),
            "errors" if args.is_empty() => reference(h.id, "errors", None),
            "errors" if arg(args, 0).map(integer).transpose()? == Some(0) && c.error.is_some() => reference(h.id, "error", Some(0)),
            "open" => {
                if c.db.is_some() {
                    return Err(AdoError::new(3705, "Connection is already open"));
                }
                if args.iter().skip(1).any(|v| !missing(v) && v != &json!("") && !v.is_null()) {
                    return Err(unsupported());
                }
                if self.objects.values().filter(|o| matches!(o,Object::Connection(c) if c.db.is_some())).count() >= 4 {
                    return Err(AdoError::new(7, "At most four ADO connections may be open per document"));
                }
                let text = arg(args, 0).map(|v| string(v, 4096)).transpose()?.unwrap_or_else(|| c.text.clone());
                let mut cap =
                    self.cap.clone().ok_or_else(|| AdoError::new(70, "Authorize a SQLite database in the application before opening ADO"))?;
                if c.mode == 1 {
                    cap.writable = false;
                    cap.create = false;
                } else if c.mode == 3 && !cap.writable {
                    return Err(AdoError::new(70, "The database capability is read-only"));
                }
                let mut db = sqlite::Database::open(&cap, &text)?;
                db.timeout = c.timeout;
                c.db = Some(db);
                c.text = text;
                c.mode = if cap.writable { 3 } else { 1 };
                empty()
            }
            "close" => {
                c.db = None;
                for o in self.objects.values_mut() {
                    if let Object::Recordset(r) = o
                        && r.connection == Some(h.id)
                    {
                        r.open = false;
                        r.data = Data::default();
                    }
                }
                empty()
            }
            "begintrans" => json!(c.db.as_mut().ok_or_else(|| AdoError::new(3704, "Connection is closed"))?.begin()?),
            "committrans" => {
                c.db.as_mut().ok_or_else(|| AdoError::new(3704, "Connection is closed"))?.commit()?;
                empty()
            }
            "rollbacktrans" => {
                c.db.as_mut().ok_or_else(|| AdoError::new(3704, "Connection is closed"))?.rollback()?;
                empty()
            }
            "execute" => {
                let source = string(arg(args, 0).ok_or_else(|| AdoError::new(449, "SQL is required"))?, 65536)?;
                let flags = option(arg(args, 2), 1)?;
                if flags & !139 != 0 {
                    return Err(unsupported());
                }
                let ty = flags & 15;
                let sql = command_sql(&source, if ty == 0 { 1 } else { ty })?;
                let budget = self.result_budget(&source, true)?;
                let data = c.db.as_mut().ok_or_else(|| AdoError::new(3704, "Connection is closed"))?.execute(&sql, &[], budget, false)?;
                let affected = data.affected;
                let result = if data.columns.is_empty() || flags & 128 != 0 {
                    nothing()
                } else {
                    self.recordset(next, data, h.id, if c.cursor == 3 { 3 } else { 0 }, source)?
                };
                return Ok(Reply { value: result, out: vec![(1, json!(affected))] });
            }
            "openschema" => {
                if option(arg(args, 0), -1)? != 20 {
                    return Err(unsupported());
                }
                let budget = self.result_budget("", true)?;
                let data=c.db.as_mut().ok_or_else(||AdoError::new(3704,"Connection is closed"))?.execute("SELECT name AS TABLE_NAME, CASE type WHEN 'view' THEN 'VIEW' ELSE 'TABLE' END AS TABLE_TYPE, NULL AS TABLE_CATALOG, NULL AS TABLE_SCHEMA FROM sqlite_schema WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY name",&[],budget,true)?;
                self.recordset(next, data, h.id, 3, String::new())?
            }
            _ => return Err(unsupported()),
        };
        Ok(value.into())
    }
    fn recordset_call(&mut self, h: &Handle, r: &mut Recordset, op: &str, m: &str, args: &[Json], v: &Json) -> AdoResult<Reply> {
        if h.kind == "fields" {
            require_open(r)?;
            return Ok(match (op, m) {
                ("items", _) => json!((0..r.data.columns.len()).map(|i| reference(h.id, "field", Some(i))).collect::<Vec<_>>()),
                (_, "count") => json!(r.data.columns.len()),
                (_, "item") => reference(
                    h.id,
                    "field",
                    Some(lookup(r.data.columns.iter().cloned(), arg(args, 0).ok_or_else(|| AdoError::new(449, "Field index is required"))?)?),
                ),
                _ => return Err(unsupported()),
            }
            .into());
        }
        if h.kind == "field" {
            require_open(r)?;
            let index = h.index.filter(|i| *i < r.data.columns.len()).ok_or_else(|| AdoError::new(3265, "Field index out of bounds"))?;
            if op == "set" {
                return Err(AdoError::new(3251, "Query recordsets are read-only; use a parameterized Command for updates"));
            }
            return Ok(match m {
                "name" => json!(r.data.columns.get(index)),
                "value" | "item" => current(r)?.get(index).cloned().ok_or_else(|| AdoError::new(3265, "Field index out of bounds"))?,
                "type" => json!(12),
                "definedsize" | "actualsize" => json!(current(r)?.get(index).and_then(Json::as_str).map(|s| s.chars().count()).unwrap_or(0)),
                _ => return Err(unsupported()),
            }
            .into());
        }
        if op == "set" {
            match m {
                "activeconnection" if !r.open => r.connection = connection_ref(v)?,
                "cursortype" if !r.open => {
                    let n = integer(v)?;
                    if !(0..=3).contains(&n) {
                        return Err(unsupported());
                    }
                    r.cursor = if n == 0 { 0 } else { 3 };
                }
                "cursorlocation" if !r.open => {
                    let n = integer(v)?;
                    if !matches!(n, 2 | 3) {
                        return Err(unsupported());
                    }
                    r.location = n as i32;
                }
                "locktype" if !r.open && integer(v)? == 1 => {}
                "source" if !r.open => r.source = string(v, 65536)?,
                "bookmark" => {
                    require_open(r)?;
                    let n = integer(v)?;
                    if n < 0 || n as usize >= r.data.rows.len() {
                        return Err(AdoError::new(3021, "Invalid bookmark"));
                    }
                    r.position = n;
                }
                _ => return Err(unsupported()),
            }
            return Ok(empty().into());
        }
        if m == "state" {
            return Ok(json!(usize::from(r.open)).into());
        }
        if m == "open" {
            if r.open {
                return Err(AdoError::new(3705, "Recordset is already open"));
            }
            let source = arg(args, 0).map(|v| string(v, 65536)).transpose()?.unwrap_or_else(|| r.source.clone());
            let conn = arg(args, 1)
                .map(connection_ref)
                .transpose()?
                .flatten()
                .or(r.connection)
                .ok_or_else(|| AdoError::new(3709, "ActiveConnection is required"))?;
            if option(arg(args, 3), 1)? != 1 {
                return Err(AdoError::new(3251, "Only read-only query recordsets are supported"));
            }
            let cursor = option(arg(args, 2), r.cursor)?;
            if !(0..=3).contains(&cursor) {
                return Err(unsupported());
            }
            let sql = command_sql(&source, option(arg(args, 4), 1)?)?;
            let budget = self.result_budget(&source, false)?;
            let data = self.run_sql(conn, &sql, &[], 2, budget, true)?;
            if data.columns.is_empty() {
                return Err(AdoError::new(3251, "Recordset.Open requires a row-returning query"));
            }
            r.data = data;
            r.open = true;
            r.position = 0;
            r.connection = Some(conn);
            r.cursor = if r.location == 3 || cursor != 0 { 3 } else { 0 };
            r.source = source;
            return Ok(empty().into());
        }
        if m == "close" {
            r.open = false;
            r.data = Data::default();
            r.position = 0;
            return Ok(empty().into());
        }
        require_open(r)?;
        let length = i64::try_from(r.data.rows.len()).map_err(|_| AdoError::new(6, "Record count overflow"))?;
        let result = match m {
            "eof" => json!(r.data.rows.is_empty() || r.position >= length),
            "bof" => json!(r.data.rows.is_empty() || r.position < 0),
            "recordcount" => json!(if r.cursor == 0 { -1 } else { length }),
            "cursortype" => json!(r.cursor),
            "cursorlocation" => json!(r.location),
            "locktype" => json!(1),
            "source" => json!(r.source),
            "activeconnection" => r.connection.map(|id| reference(id, "connection", None)).unwrap_or_else(nothing),
            "fields" if args.is_empty() => reference(h.id, "fields", None),
            "fields" | "item" => reference(
                h.id,
                "field",
                Some(lookup(r.data.columns.iter().cloned(), arg(args, 0).ok_or_else(|| AdoError::new(449, "Field index is required"))?)?),
            ),
            "bookmark" if r.cursor != 0 => {
                current(r)?;
                json!(r.position)
            }
            "absoluteposition" => json!(if r.cursor == 0 {
                -1
            } else if r.position < 0 {
                -2
            } else if r.position >= length {
                -3
            } else {
                r.position + 1
            }),
            "movenext" => {
                if r.position >= length {
                    return Err(AdoError::new(3021, "Already at EOF"));
                }
                r.position += 1;
                empty()
            }
            "movefirst" | "movelast" | "moveprevious" | "move" => {
                if r.cursor == 0 {
                    return Err(unsupported());
                }
                if length == 0 {
                    return Err(AdoError::new(3021, "No current record"));
                }
                r.position = match m {
                    "movefirst" => 0,
                    "movelast" => length - 1,
                    "moveprevious" => r.position.saturating_sub(1).max(-1),
                    _ => r
                        .position
                        .saturating_add(integer(arg(args, 0).ok_or_else(|| AdoError::new(449, "Move count is required"))?)?)
                        .clamp(-1, length),
                };
                empty()
            }
            "getrows" => {
                if arg(args, 1).is_some() || arg(args, 2).is_some() {
                    return Err(unsupported());
                }
                let n = arg(args, 0).map(integer).transpose()?.unwrap_or(-1);
                if n == 0 || n < -1 {
                    return Err(AdoError::new(5, "Invalid GetRows count"));
                }
                let start = usize::try_from(r.position.max(0)).unwrap_or(r.data.rows.len()).min(r.data.rows.len());
                let count = if n == -1 { r.data.rows.len() - start } else { usize::try_from(n).unwrap_or(0).min(r.data.rows.len() - start) };
                let mut values = Vec::new();
                for col in 0..r.data.columns.len() {
                    for row in r.data.rows.iter().skip(start).take(count) {
                        values.push(row.get(col).cloned().unwrap_or(Json::Null));
                    }
                }
                r.position = i64::try_from(start + count).unwrap_or(length);
                json!({"array":{"bounds":[[0,r.data.columns.len() as i64-1],[0,count as i64-1]],"values":values}})
            }
            _ => return Err(unsupported()),
        };
        Ok(result.into())
    }
    fn command(&mut self, next: &mut u64, h: &Handle, c: &mut Command, access: Access<'_>) -> AdoResult<Reply> {
        let Access { op, member: m, args, value: v } = access;
        if h.kind == "parameters" {
            return Ok(match (op, m) {
                ("items", _) => json!(c.parameters.iter().map(|id| reference(*id, "parameter", None)).collect::<Vec<_>>()),
                (_, "count") => json!(c.parameters.len()),
                (_, "append") => {
                    let p = Handle::parse(arg(args, 0).ok_or_else(|| AdoError::new(449, "Parameter is required"))?)?;
                    let parameter = self
                        .objects
                        .get(&p.id)
                        .and_then(|o| if let Object::Parameter(p) = o { Some(p) } else { None })
                        .filter(|_| p.kind == "parameter")
                        .ok_or_else(|| AdoError::new(13, "Parameter object required"))?;
                    parameter.validate(true)?;
                    if c.parameters.len() >= 256
                        || c.parameters.contains(&p.id)
                        || !parameter.name.is_empty()
                            && c.parameters
                                .iter()
                                .any(|id| matches!(self.objects.get(id),Some(Object::Parameter(p)) if p.name.eq_ignore_ascii_case(&parameter.name)))
                    {
                        return Err(AdoError::new(3708, "Duplicate parameter or parameter limit exceeded"));
                    }
                    c.parameters.push(p.id);
                    empty()
                }
                (_, "item" | "delete") => {
                    let i = lookup(
                        c.parameters.iter().map(|id| match self.objects.get(id) {
                            Some(Object::Parameter(p)) => p.name.clone(),
                            _ => String::new(),
                        }),
                        arg(args, 0).ok_or_else(|| AdoError::new(449, "Parameter index is required"))?,
                    )?;
                    let id = c.parameters.get(i).copied().ok_or_else(|| AdoError::new(3265, "Parameter index out of bounds"))?;
                    if m == "delete" {
                        c.parameters.remove(i);
                        empty()
                    } else {
                        reference(id, "parameter", None)
                    }
                }
                _ => return Err(unsupported()),
            }
            .into());
        }
        if op == "set" {
            match m {
                "activeconnection" => c.connection = connection_ref(v)?,
                "commandtext" => c.text = string(v, 65536)?,
                "commandtype" => {
                    let n = integer(v)?;
                    if !matches!(n, 1 | 2 | 8) {
                        return Err(unsupported());
                    }
                    c.ty = n as i32;
                }
                "commandtimeout" => c.timeout = timeout(v)?,
                _ => return Err(unsupported()),
            }
            return Ok(empty().into());
        }
        let value = match m {
            "activeconnection" => c.connection.map(|id| reference(id, "connection", None)).unwrap_or_else(nothing),
            "commandtext" => json!(c.text),
            "commandtype" => json!(c.ty),
            "commandtimeout" => json!(c.timeout),
            "parameters" if args.is_empty() => reference(h.id, "parameters", None),
            "parameters" => {
                let i = lookup(
                    c.parameters.iter().map(|id| match self.objects.get(id) {
                        Some(Object::Parameter(p)) => p.name.clone(),
                        _ => String::new(),
                    }),
                    arg(args, 0).ok_or_else(|| AdoError::new(449, "Parameter index is required"))?,
                )?;
                reference(c.parameters.get(i).copied().ok_or_else(|| AdoError::new(3265, "Parameter index out of bounds"))?, "parameter", None)
            }
            "createparameter" => {
                let mut p = Parameter::default();
                if let Some(v) = arg(args, 0) {
                    p.name = string(v, 256)?;
                }
                if let Some(v) = arg(args, 1) {
                    p.ty = i32::try_from(integer(v)?).map_err(|_| AdoError::new(6, "Parameter type overflow"))?;
                }
                if let Some(v) = arg(args, 2) {
                    p.direction = i32::try_from(integer(v)?).map_err(|_| AdoError::new(6, "Parameter direction overflow"))?;
                }
                if let Some(v) = arg(args, 3) {
                    p.size =
                        usize::try_from(integer(v)?).ok().filter(|n| *n <= 65536).ok_or_else(|| AdoError::new(5, "Parameter size out of bounds"))?;
                }
                if let Some(v) = arg(args, 4) {
                    p.value = v.clone();
                }
                p.validate(false)?;
                self.alloc(next, Object::Parameter(p))?
            }
            "execute" => {
                let conn = c.connection.ok_or_else(|| AdoError::new(3709, "ActiveConnection is required"))?;
                let mut params = Vec::new();
                if let Some(v) = arg(args, 1) {
                    let a = v.get("array").ok_or_else(unsupported)?;
                    let values = a.get("values").and_then(Json::as_array).filter(|a| a.len() <= 256).ok_or_else(unsupported)?;
                    for v in values {
                        params.push((String::new(), v.clone()));
                    }
                } else {
                    for id in &c.parameters {
                        let p = match self.objects.get(id) {
                            Some(Object::Parameter(p)) => p,
                            _ => return Err(AdoError::new(91, "Parameter has expired")),
                        };
                        p.validate(true)?;
                        params.push((p.name.clone(), p.value.clone()));
                    }
                }
                let flags = option(arg(args, 2), 0)?;
                if flags & !128 != 0 {
                    return Err(unsupported());
                }
                let sql = command_sql(&c.text, c.ty)?;
                let budget = self.result_budget(&c.text, true)?;
                let data = self.run_sql(conn, &sql, &params, c.timeout, budget, false)?;
                let affected = data.affected;
                let result =
                    if data.columns.is_empty() || flags & 128 != 0 { nothing() } else { self.recordset(next, data, conn, 0, c.text.clone())? };
                return Ok(Reply { value: result, out: vec![(0, json!(affected))] });
            }
            _ => return Err(unsupported()),
        };
        Ok(value.into())
    }
    fn parameter(p: &mut Parameter, op: &str, m: &str, v: &Json) -> AdoResult<Json> {
        if op == "set" {
            let mut next = p.clone();
            match m {
                "name" => next.name = string(v, 256)?,
                "value" | "item" => next.value = v.clone(),
                "type" => next.ty = i32::try_from(integer(v)?).map_err(|_| AdoError::new(6, "Type overflow"))?,
                "direction" => next.direction = i32::try_from(integer(v)?).map_err(|_| AdoError::new(6, "Direction overflow"))?,
                "size" => {
                    next.size = usize::try_from(integer(v)?).ok().filter(|n| *n <= 65536).ok_or_else(|| AdoError::new(5, "Invalid parameter size"))?
                }
                _ => return Err(unsupported()),
            };
            next.validate(false)?;
            *p = next;
            return Ok(empty());
        }
        Ok(match m {
            "name" => json!(p.name),
            "value" | "item" => p.value.clone(),
            "type" => json!(p.ty),
            "direction" => json!(p.direction),
            "size" => json!(p.size),
            _ => return Err(unsupported()),
        })
    }
}
impl Parameter {
    fn validate(&self, complete: bool) -> AdoResult<()> {
        if self.direction != 1 {
            return Err(AdoError::new(3251, "Only input parameters are supported"));
        }
        let text = matches!(self.ty, 129 | 130 | 200 | 201 | 202 | 203);
        if !text && !matches!(self.ty, 2 | 3 | 4 | 5 | 6 | 7 | 11 | 12 | 14 | 16 | 17 | 18 | 19 | 20 | 21 | 131) {
            return Err(unsupported());
        }
        if self.value.is_array() || self.value.is_object() || self.value.as_str().is_some_and(|s| s.len() > 65536) {
            return Err(AdoError::new(13, "Parameter value must be a bounded scalar"));
        }
        if text {
            if complete && self.size == 0 {
                return Err(AdoError::new(3708, "Text parameter requires a positive Size"));
            }
            if let Some(value) = self.value.as_str() {
                if self.size > 0 && value.chars().count() > self.size {
                    return Err(AdoError::new(3708, "Parameter value exceeds Size"));
                }
            } else if !self.value.is_null() {
                return Err(AdoError::new(13, "Text parameter requires text or Null"));
            }
        }
        if !self.value.is_null() && !text && self.ty != 12 {
            if self.ty == 11 {
                if !self.value.is_boolean() {
                    return Err(AdoError::new(13, "Boolean parameter requires a Boolean"));
                }
            } else {
                let n = self
                    .value
                    .as_f64()
                    .filter(|n| n.is_finite() && n.abs() <= 9_007_199_254_740_991.)
                    .ok_or_else(|| AdoError::new(13, "Numeric parameter requires a finite exact-range number"))?;
                let range = match self.ty {
                    2 => Some((-32768., 32767.)),
                    3 => Some((-2147483648., 2147483647.)),
                    16 => Some((-128., 127.)),
                    17 => Some((0., 255.)),
                    18 => Some((0., 65535.)),
                    19 => Some((0., 4294967295.)),
                    20 => Some((-9007199254740991., 9007199254740991.)),
                    21 => Some((0., 9007199254740991.)),
                    _ => None,
                };
                if range.is_some_and(|(lo, hi)| n.fract() != 0. || n < lo || n > hi) {
                    return Err(AdoError::new(6, "Integer parameter out of range"));
                }
            }
        }
        Ok(())
    }
}
