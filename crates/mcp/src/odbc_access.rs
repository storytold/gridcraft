//! The data sources an agent may query through ODBC.
//!
//! The ODBC commands connect to a database with whatever the machine's data sources and the
//! caller's credentials allow, so an MCP server runs them only for the data sources it was
//! started with (`gridcraft-cli mcp --allow-odbc-dsn NAME`, repeatable), the way DeckCraft's
//! automation roots confine the files an agent reaches. [`OdbcGate`] checks every call before it
//! reaches the backend, whichever tool or resource made it (`execute_command` included):
//!
//! - Without an allowed data source, every ODBC command is refused.
//! - `data.odbcTest`, `data.odbcPreview` and `data.fromOdbc` must name an allowed `dsn`
//!   (compared without regard to ASCII case, as Windows does). A `connectionString` is always
//!   refused: it chooses its own driver, server and files.
//! - `data.odbcSources` answers with the allowed data sources that exist, and no drivers.
//! - `data.odbcStatus`, `data.odbcCancel` and `data.odbcApply` act only on jobs this server
//!   started, so an agent can't read or apply a job someone else started in the app.
//!
//! The check goes by command id ([`gridcraft_engine::cmd::odbc::CONNECTING`] and
//! [`gridcraft_engine::cmd::odbc::JOBS`]). Stored scripts can't run these commands at all
//! (`automate.runScript` refuses them), so a script can't carry a query past this gate.

use std::collections::HashSet;

use gridcraft_engine::cmd::odbc::{CONNECTING, JOBS};
use serde_json::{Value, json};

use crate::backend::Backend;

/// Most jobs one server remembers; older ids are forgotten (their jobs are long finished).
const MAX_JOBS: usize = 4096;

/// The data sources an MCP server's agent may query; none by default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OdbcAccess {
    dsns: Vec<String>,
}

impl OdbcAccess {
    /// No ODBC access: every ODBC command is refused.
    pub fn none() -> Self {
        Self::default()
    }

    /// Access to the data sources named `names` (DSNs). A name that is empty or has spaces at
    /// either end is an error, so a mistyped flag can't grant something else.
    pub fn data_sources<I, S>(names: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut dsns: Vec<String> = Vec::new();
        for name in names {
            let name = name.into();
            if name.trim().is_empty() || name.trim() != name {
                return Err(format!("`{name}` is not an ODBC data source name"));
            }
            if !dsns.iter().any(|d| d.eq_ignore_ascii_case(&name)) {
                dsns.push(name);
            }
        }
        Ok(Self { dsns })
    }

    /// The allowed data source names.
    pub fn allowed(&self) -> &[String] {
        &self.dsns
    }

    fn allows(&self, dsn: &str) -> bool {
        self.dsns.iter().any(|d| d.eq_ignore_ascii_case(dsn))
    }

    fn not_granted() -> String {
        "ODBC access is not granted to this MCP server: start it with `gridcraft-cli mcp --allow-odbc-dsn <name>` \
         to let agents query that data source"
            .into()
    }
}

/// A backend whose ODBC commands go through [`OdbcAccess`].
pub(crate) struct OdbcGate {
    inner: Box<dyn Backend>,
    access: OdbcAccess,
    jobs: HashSet<String>,
}

impl OdbcGate {
    pub(crate) fn new(inner: Box<dyn Backend>, access: OdbcAccess) -> Self {
        Self { inner, access, jobs: HashSet::new() }
    }

    /// Refuses a connecting command whose params don't name an allowed `dsn`.
    fn check_connection(&self, id: &str, params: Option<&Value>) -> Result<(), String> {
        let empty = serde_json::Map::new();
        let p = match params {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(o)) => o,
            Some(_) => return Err(format!("`params` of `{id}` must be an object")),
        };
        if p.get("connectionString").is_some_and(|v| !v.is_null()) {
            return Err(format!("{id}: this MCP server can't pass a `connectionString`; name an allowed `dsn` instead"));
        }
        let Some(dsn) = p.get("dsn").and_then(Value::as_str) else {
            return Err(format!("{id}: name an allowed `dsn` ({})", self.access.allowed().join(", ")));
        };
        if !self.access.allows(dsn) {
            return Err(format!("{id}: ODBC data source `{dsn}` is not allowed for this MCP server (allowed: {})", self.access.allowed().join(", ")));
        }
        Ok(())
    }

    fn remember(&mut self, result: &Value) {
        if let Some(id) = result.get("jobId").and_then(Value::as_str) {
            if self.jobs.len() >= MAX_JOBS {
                self.jobs.clear();
            }
            self.jobs.insert(id.to_string());
        }
    }

    /// The allowed data sources among those the machine lists, and no drivers.
    fn filter_sources(&self, result: Value) -> Value {
        let listed: Vec<Value> = result
            .get("dataSources")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter(|d| d.as_str().is_some_and(|d| self.access.allows(d))).cloned().collect())
            .unwrap_or_default();
        json!({"dataSources": listed, "drivers": []})
    }
}

/// The command a call runs and its params: `engine.execute` (and the control channel's
/// `command` / `ui.menu.invoke`) carry it in the envelope, a read-only call is named by it.
fn command_of<'a>(method: &'a str, params: &'a Value) -> (&'a str, Option<&'a Value>) {
    match method {
        "engine.execute" | "command" | "ui.menu.invoke" => {
            // The control channel takes `command`, else `id`: read them in the same order.
            let id = params.get("command").and_then(Value::as_str).or_else(|| params.get("id").and_then(Value::as_str)).unwrap_or("");
            (id, params.get("params"))
        }
        m => (m, Some(params)),
    }
}

impl Backend for OdbcGate {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let (id, cmd_params) = command_of(method, &params);
        let connecting = CONNECTING.contains(&id);
        let job = JOBS.contains(&id);
        if !connecting && !job {
            return self.inner.call(method, params);
        }
        let id = id.to_string();
        if self.access.allowed().is_empty() {
            return Err(format!("{id}: {}", OdbcAccess::not_granted()));
        }
        if job {
            let owned = cmd_params.and_then(|p| p.get("jobId")).and_then(Value::as_str).is_some_and(|j| self.jobs.contains(j));
            if !owned {
                return Err(format!("{id}: this MCP server can only act on ODBC jobs it started"));
            }
            return self.inner.call(method, params);
        }
        if id == "data.odbcSources" {
            let result = self.inner.call(method, params)?;
            return Ok(self.filter_sources(result));
        }
        self.check_connection(&id, cmd_params)?;
        let result = self.inner.call(method, params)?;
        self.remember(&result);
        Ok(result)
    }

    fn has_ui(&self) -> bool {
        self.inner.has_ui()
    }

    fn describe(&self) -> String {
        let odbc = if self.access.allowed().is_empty() {
            "ODBC off".to_string()
        } else {
            format!("ODBC data sources allowed: {}", self.access.allowed().join(", "))
        };
        format!("{}; {odbc}", self.inner.describe())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// Records the calls it gets and answers like the engine's ODBC commands.
    struct Fake {
        calls: std::rc::Rc<std::cell::RefCell<Vec<(String, Value)>>>,
        next: u64,
    }

    impl Backend for Fake {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            self.calls.borrow_mut().push((method.to_string(), params.clone()));
            let (id, _) = command_of(method, &params);
            match id {
                "data.odbcSources" => Ok(json!({"dataSources": ["Reporting", "Payroll", "reporting2"], "drivers": ["PostgreSQL Unicode"]})),
                "data.odbcTest" | "data.odbcPreview" | "data.fromOdbc" => {
                    self.next += 1;
                    Ok(json!({"jobId": format!("job-{}", self.next), "state": "running"}))
                }
                _ => Ok(json!({"ok": id})),
            }
        }
        fn has_ui(&self) -> bool {
            false
        }
        fn describe(&self) -> String {
            "fake".into()
        }
    }

    type Calls = std::rc::Rc<std::cell::RefCell<Vec<(String, Value)>>>;

    fn gate(dsns: &[&str]) -> (OdbcGate, Calls) {
        let calls: Calls = Default::default();
        let fake = Fake { calls: calls.clone(), next: 0 };
        (OdbcGate::new(Box::new(fake), OdbcAccess::data_sources(dsns.iter().copied()).unwrap()), calls)
    }

    fn exec(g: &mut OdbcGate, id: &str, params: Value) -> Result<Value, String> {
        g.call("engine.execute", json!({"command": id, "params": params}))
    }

    #[test]
    fn without_an_allowed_data_source_every_odbc_command_is_refused() {
        let (mut g, calls) = gate(&[]);
        for id in CONNECTING.iter().chain(JOBS) {
            let p = json!({"dsn": "Reporting", "sql": "SELECT 1", "jobId": "job-1"});
            let err = exec(&mut g, id, p.clone()).unwrap_err();
            assert!(err.contains("not granted") && err.contains("--allow-odbc-dsn"), "{id}: {err}");
            // Named directly as a method, as read-only calls are, it is refused the same way.
            assert!(g.call(id, p).unwrap_err().contains("not granted"), "{id}");
            // So is the control channel's other spelling of the envelope.
            assert!(g.call("command", json!({"id": id, "params": {"dsn": "Reporting"}})).is_err(), "{id}");
        }
        assert!(calls.borrow().is_empty(), "nothing reached the backend: {:?}", calls.borrow());
        // Other commands pass through untouched.
        assert_eq!(exec(&mut g, "cell.set", json!({"cell": "A1", "input": "1"})).unwrap(), json!({"ok": "cell.set"}));
        assert!(g.describe().contains("ODBC off"));
    }

    #[test]
    fn only_allowed_data_sources_are_queried() {
        let (mut g, calls) = gate(&["Reporting"]);
        for id in ["data.odbcTest", "data.odbcPreview", "data.fromOdbc"] {
            exec(&mut g, id, json!({"dsn": "reporting", "sql": "SELECT 1"})).unwrap();
            let err = exec(&mut g, id, json!({"dsn": "Payroll", "sql": "SELECT 1"})).unwrap_err();
            assert!(err.contains("`Payroll` is not allowed") && err.contains("Reporting"), "{err}");
            let err = exec(&mut g, id, json!({"connectionString": "Driver={PostgreSQL};Server=evil", "sql": "SELECT 1"})).unwrap_err();
            assert!(err.contains("connectionString"), "{err}");
            let err = exec(&mut g, id, json!({"dsn": "Reporting", "connectionString": "Server=evil", "sql": "SELECT 1"})).unwrap_err();
            assert!(err.contains("connectionString"), "{err}");
            assert!(exec(&mut g, id, json!({"sql": "SELECT 1"})).unwrap_err().contains("dsn"));
            assert!(exec(&mut g, id, json!({"dsn": ["Reporting"]})).is_err());
            assert!(exec(&mut g, id, json!({"dsn": 7})).is_err());
            assert!(g.call("engine.execute", json!({"command": id, "params": "dsn=Reporting"})).is_err());
        }
        let reached: Vec<String> = calls.borrow().iter().map(|(_, p)| p["params"]["dsn"].as_str().unwrap_or("").to_string()).collect();
        assert_eq!(reached, ["reporting", "reporting", "reporting"], "only the allowed data source reached the backend");
        assert!(g.describe().contains("Reporting"));
    }

    #[test]
    fn sources_list_only_the_allowed_data_sources() {
        let (mut g, _) = gate(&["reporting", "Missing"]);
        let r = exec(&mut g, "data.odbcSources", json!({})).unwrap();
        assert_eq!(r, json!({"dataSources": ["Reporting"], "drivers": []}));
    }

    #[test]
    fn jobs_are_reachable_only_by_the_server_that_started_them() {
        let (mut g, calls) = gate(&["Reporting"]);
        let job = exec(&mut g, "data.fromOdbc", json!({"dsn": "Reporting", "sql": "SELECT 1"})).unwrap();
        let job = job["jobId"].as_str().unwrap().to_string();
        for id in JOBS {
            exec(&mut g, id, json!({"jobId": job})).unwrap();
            let err = exec(&mut g, id, json!({"jobId": "job-99"})).unwrap_err();
            assert!(err.contains("jobs it started"), "{err}");
            assert!(exec(&mut g, id, json!({})).is_err());
            assert!(exec(&mut g, id, json!({"jobId": 1})).is_err());
        }
        assert_eq!(calls.borrow().len(), 1 + JOBS.len(), "refused job calls never reached the backend");
    }

    #[test]
    fn data_source_names_are_checked() {
        for bad in ["", " ", " Reporting", "Reporting "] {
            assert!(OdbcAccess::data_sources([bad]).is_err(), "{bad:?}");
        }
        assert_eq!(OdbcAccess::data_sources(["A", "a", "B"]).unwrap().allowed(), ["A", "B"]);
        assert!(OdbcAccess::none().allowed().is_empty());
    }
}
