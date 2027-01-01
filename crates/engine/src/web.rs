//! Tables from web addresses (Data › From Web, #1356): importing one, refreshing it, and refreshing
//! it by time while the workbook is open.
//!
//! The engine never opens a connection. A command that needs data queues a [`WebJob`]; a host that
//! can fetch ([`WebState::host`]) takes the jobs, fetches each off the UI thread and hands the
//! response back with [`Session::deliver_web`], which writes it as one undo step. Without such a
//! host the commands say so.
//!
//! **Nothing is fetched until the person allows it.** A workbook's saved connections, their interval
//! and "refresh on open" included, are settings a file carries, and a file may come from anyone. An
//! address is fetched only when its site was allowed for that workbook in this session: by
//! importing from it, or with `data.allowConnections`. An agent or a script can do neither. (An
//! allowed site may redirect to another public one; the host follows that.) The
//! permission is never saved, so a reopened workbook asks again. A look at an address the person
//! gives (`data.webPreview`) fetches that once and allows nothing.
//!
//! **A refresh that fails changes nothing**, so the last good data stays, in the sheet and in the
//! file. The whole response is read and checked first ([`read`]), then written at once ([`apply`]).

mod apply;
mod pages;
mod read;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gridcraft_model::{WebConnection, WebFormat, Workbook};
use serde_json::{Value as Json, json};

use crate::file_access::AutomationRoots;
use crate::{DocState, EngineError, HistoryEntry, Result, Session, Target, UiRequest};

/// The most data a host may hand over for one job, in bytes; it must refuse a longer response, not
/// cut it.
pub const MAX_RESPONSE_BYTES: usize = 64 << 20;
/// The undo step of refreshes by time. Consecutive ones share a step, so a workbook left open
/// doesn't lose the person's own steps to them.
const TIMED_STEP: &str = "Timed Refresh";
/// Rows and columns a preview shows of each table.
const PREVIEW: (usize, usize) = (8, 8);
/// Tables a preview lists.
const PREVIEW_TABLES: usize = 100;

/// One address for the host to fetch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebJob {
    /// Hand the response back under this id.
    pub id: u64,
    /// An `https` address without a user name or password.
    pub url: String,
}

/// What the host received: a successful answer's whole body, decompressed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebResponse {
    /// The `Content-Type` header, or empty.
    pub content_type: String,
    pub body: Vec<u8>,
}

/// What a job's data is for.
#[derive(Clone, Debug)]
enum Purpose {
    /// A look at what an address holds.
    Preview(String),
    Import(Import),
    Refresh {
        table: u32,
        url: String,
        format: WebFormat,
        timed: bool,
        /// Refresh All asked for it: PivotTables that read the table follow.
        pivots: bool,
    },
}

/// What `data.fromWeb` was asked for.
#[derive(Clone, Debug, Default)]
pub(crate) struct Import {
    pub url: String,
    /// `html`, `csv` or `json`; found out from the response when not given.
    pub format: Option<&'static str>,
    /// The page's table by name (the first by default), and which one of that name.
    pub page_table: Option<String>,
    pub occurrence: u32,
    /// The new sheet's name.
    pub sheet: Option<String>,
    /// The worksheet table to fill instead of a new one.
    pub into: Option<IntoTable>,
    /// The connection's name.
    pub name: Option<String>,
    pub interval_minutes: u32,
    pub refresh_on_open: bool,
}

/// The table an import fills, and the workbook as it was when it was asked for. The id alone isn't
/// enough: a table that goes while the data is on its way leaves it to the next one made.
#[derive(Clone, Debug)]
pub(crate) struct IntoTable {
    pub id: u32,
    pub was: Arc<Workbook>,
}

#[derive(Clone, Debug)]
struct Waiting {
    doc: u64,
    /// The folders of the agent that asked for it.
    agent: Option<Arc<AutomationRoots>>,
    purpose: Purpose,
}

/// What this session knows about a table's refreshes.
#[derive(Clone, Debug, Default)]
struct Status {
    /// When the last refresh started, or the table came to be allowed ([`WebState::now_ms`]).
    attempted: f64,
    /// When data last came in this session.
    refreshed: Option<f64>,
    /// Why the last refresh failed; `None` after one that worked.
    error: Option<String>,
}

/// The last page looked at with `data.webPreview`, kept so importing from it doesn't fetch again.
#[derive(Clone, Debug)]
struct Preview {
    url: String,
    /// What was found, or why nothing was.
    found: std::result::Result<Json, String>,
    response: WebResponse,
}

/// The session's web state. Nothing here is saved.
#[derive(Default)]
pub struct WebState {
    /// This session's host fetches jobs ([`Session::take_web_jobs`]).
    pub host: bool,
    /// The host's clock in milliseconds, set before each tick; only differences count.
    now_ms: f64,
    next_id: u64,
    queue: Vec<WebJob>,
    waiting: HashMap<u64, Waiting>,
    /// Sites the person allowed, by workbook ([`crate::DocState::uid`]).
    allowed: HashSet<(u64, String)>,
    /// By workbook and table id.
    status: HashMap<(u64, u32), Status>,
    /// By workbook.
    previews: HashMap<u64, Preview>,
    /// The response `data.receiveWebData` takes.
    arrived: Option<(Waiting, WebResponse)>,
}

fn other(m: impl Into<String>) -> EngineError {
    EngineError::Other(m.into())
}

/// The site an address belongs to (`https://example.com`), which is what the person allows. Only
/// `https` addresses without a user name or password have one: anything else isn't fetched, as the
/// data could be changed on its way, or a password would be saved in the workbook.
fn site(address: &str) -> std::result::Result<String, &'static str> {
    if !WebConnection::is_web_url(address) {
        return Err("The address isn't a complete web address.");
    }
    let url = url::Url::parse(address).map_err(|_| "The address isn't a complete web address.")?;
    if url.scheme() != "https" {
        return Err("Only addresses that start with https:// can be used.");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("An address with a user name or password can't be used: it would be saved in the workbook.");
    }
    Ok(url.origin().ascii_serialization())
}

/// A connection's name as it can be shown. A file may name one after its address, which may hold a
/// key or a password: that one is shown as its site.
fn title(c: &WebConnection) -> String {
    let address = c.url.split_once("://").map_or(c.url.as_str(), |(_, rest)| rest);
    let host = address.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit('@').next().unwrap_or_default().to_ascii_lowercase();
    let name = c.name.to_ascii_lowercase();
    let holds_host = |around: String| !host.is_empty() && name.contains(&around);
    let holds_address =
        name.contains("://") || holds_host(format!("@{host}")) || ['/', '?', '#'].iter().any(|end| holds_host(format!("{host}{end}")));
    if holds_address { host } else { c.name.clone() }
}

/// Whether the person at the keyboard is acting, not an agent held to its folders or a script.
fn by_person() -> bool {
    crate::file_access::current().is_none() && !crate::io::in_script()
}

fn no_host(s: &Session) -> Result<()> {
    // A macro may be tried out and put back, and the data would arrive after it ended.
    if crate::io::in_script() {
        return Err(other("Scripts and macros can't fetch from the web."));
    }
    if s.web.host { Ok(()) } else { Err(other("Web data can't be fetched here. Open the workbook in the GridCraft desktop app to refresh it.")) }
}

impl WebState {
    /// Whether a response is being handed over for `data.receiveWebData` to write.
    pub(crate) fn has_arrived(&self) -> bool {
        self.arrived.is_some()
    }

    fn is_allowed(&self, doc: u64, address: &str) -> bool {
        site(address).is_ok_and(|site| self.allowed.contains(&(doc, site)))
    }

    /// Drops what is kept for a workbook that closes.
    pub(crate) fn forget(&mut self, doc: u64) {
        self.waiting.retain(|_, w| w.doc != doc);
        self.allowed.retain(|(d, _)| *d != doc);
        self.status.retain(|(d, _), _| *d != doc);
        self.previews.remove(&doc);
    }

    fn refreshing(&self, doc: u64, id: u32) -> bool {
        self.waiting.values().any(|w| w.doc == doc && matches!(&w.purpose, Purpose::Refresh { table, .. } if *table == id))
    }

    fn push(&mut self, doc: u64, url: String, purpose: Purpose) {
        self.next_id += 1;
        let agent = crate::file_access::current().filter(|_| !matches!(purpose, Purpose::Refresh { timed: true, .. }));
        self.waiting.insert(self.next_id, Waiting { doc, agent, purpose });
        // As a browser would ask for it: `münchen.de` by its ASCII name, an `å` in its path as `%C3%A5`.
        let url = url::Url::parse(&url).map_or(url, String::from);
        self.queue.push(WebJob { id: self.next_id, url });
    }

    /// Queues a refresh of the table `c` fills, unless one is on its way.
    fn push_refresh(&mut self, doc: u64, c: &WebConnection, timed: bool, pivots: bool) {
        let Some(table) = c.table_id else { return };
        if self.refreshing(doc, table) {
            for w in self.waiting.values_mut().filter(|w| w.doc == doc) {
                if let Purpose::Refresh { table: on_its_way, pivots: follow, .. } = &mut w.purpose {
                    *follow |= pivots && *on_its_way == table;
                }
            }
            return;
        }
        self.status.entry((doc, table)).or_default().attempted = self.now_ms;
        self.push(doc, c.url.clone(), Purpose::Refresh { table, url: c.url.clone(), format: c.format.clone(), timed, pivots });
    }
}

/// The connection named `name`; a name two of them share picks neither.
fn named<'a>(d: &'a DocState, name: &str) -> Result<&'a WebConnection> {
    let mut found = d.wb.web_connections.iter().filter(|c| c.name == name);
    match (found.next(), found.next()) {
        (Some(c), None) => Ok(c),
        (None, _) => Err(other("There is no web connection with that name.")),
        _ => Err(other("More than one web connection has that name.")),
    }
}

/// `data.webPreview`: queues a look at what an address holds. `data.webConnections` returns it.
pub(crate) fn preview(s: &mut Session, url: &str) -> Result<Json> {
    no_host(s)?;
    let doc = s.doc()?.uid;
    allow_new(s, doc, url, false)?;
    // An earlier look that is still on its way isn't wanted any more.
    s.web.waiting.retain(|_, w| w.doc != doc || !matches!(w.purpose, Purpose::Preview(_)));
    s.web.previews.remove(&doc);
    s.web.push(doc, url.to_string(), Purpose::Preview(url.to_string()));
    Ok(json!({"fetching": 1}))
}

/// Accepts an address the person just gave, and allows its site if they `import` from it; an
/// agent's must be allowed already.
fn allow_new(s: &mut Session, doc: u64, url: &str, import: bool) -> Result<()> {
    let site = site(url).map_err(other)?;
    if by_person() {
        if import {
            s.web.allowed.insert((doc, site));
        }
    } else if !s.web.allowed.contains(&(doc, site.clone())) {
        return Err(other(format!(
            "{site} isn't allowed for this workbook. The person using GridCraft can allow it by importing from it with Data › From Web."
        )));
    }
    Ok(())
}

/// `data.fromWeb`: imports from the page last previewed, or queues the fetch.
pub(crate) fn import(s: &mut Session, import: Import) -> Result<Json> {
    no_host(s)?;
    let d = s.doc()?;
    let doc = d.uid;
    site(&import.url).map_err(other)?;
    apply::check_import(d, &import)?;
    allow_new(s, doc, &import.url, true)?;
    if s.web.previews.get(&doc).is_some_and(|p| p.url == import.url && p.found.is_ok())
        && let Some(p) = s.web.previews.remove(&doc)
    {
        let r = unjournaled(s, |s| apply::import(s, &import, &p.response));
        match &r {
            Ok((table, _)) => s.web.imported(doc, *table),
            // Still good for another try, with another table or sheet name.
            Err(_) => {
                s.web.previews.insert(doc, p);
            }
        }
        return r.map(|(_, r)| r);
    }
    s.web.push(doc, import.url.clone(), Purpose::Import(import));
    Ok(json!({"fetching": 1}))
}

/// `data.refreshConnection`: queues a refresh of one connection.
pub(crate) fn refresh(s: &mut Session, name: &str) -> Result<Json> {
    no_host(s)?;
    let d = s.doc()?;
    let (doc, c) = (d.uid, named(d, name)?.clone());
    can_refresh(s, d, &c).map_err(other)?;
    s.web.push_refresh(doc, &c, false, false);
    Ok(json!({"fetching": 1}))
}

const NO_TABLE_OF_ITS_OWN: &str = "The table this connection fills isn't in the workbook, or another connection fills it too.";

/// Whether `c` fills a table that is still in the workbook, and is the only one that does.
fn has_table(d: &DocState, c: &WebConnection) -> bool {
    c.table_id.is_some_and(|id| {
        d.wb.sheets.iter().any(|sh| sh.tables.iter().any(|t| t.id == id))
            && d.wb.web_connections.iter().filter(|o| o.table_id == Some(id)).count() == 1
    })
}

fn can_refresh(s: &Session, d: &DocState, c: &WebConnection) -> std::result::Result<(), String> {
    if !has_table(d, c) {
        return Err(NO_TABLE_OF_ITS_OWN.into());
    }
    let site = site(&c.url)?;
    if !s.web.allowed.contains(&(d.uid, site.clone())) {
        return Err(format!("{site} isn't allowed for this workbook yet. Allow it in Data › Queries & Connections."));
    }
    Ok(())
}

/// The web part of `data.refreshAll`: queues every connection it may, and says why not for the
/// others. `None` when the workbook has none.
pub(crate) fn refresh_all(s: &mut Session) -> Result<Option<(usize, Vec<Json>)>> {
    let d = s.doc()?;
    let (doc, all) = (d.uid, d.wb.web_connections.clone());
    if all.is_empty() {
        return Ok(None);
    }
    let (mut fetching, mut errors) = (0, vec![]);
    for c in &all {
        match no_host(s).map_err(|e| e.to_string()).and_then(|()| can_refresh(s, s.doc().map_err(|e| e.to_string())?, c)) {
            Ok(()) => {
                s.web.push_refresh(doc, c, false, true);
                fetching += 1;
            }
            Err(e) => errors.push(json!({"connection": c.name, "error": e})),
        }
    }
    Ok(Some((fetching, errors)))
}

/// `data.allowConnections`: the person lets this workbook fetch from `sites`, those of its
/// connections they were shown, or (`None`) takes every permission back. Connections set to refresh
/// on open refresh now, as they couldn't before.
pub(crate) fn allow(s: &mut Session, sites: Option<Vec<String>>) -> Result<Json> {
    if !by_person() {
        return Err(other("Only the person using GridCraft can allow a workbook to fetch from the web."));
    }
    let d = s.doc()?;
    let (doc, all) = (d.uid, d.wb.web_connections.clone());
    let Some(mut sites) = sites else {
        s.web.allowed.retain(|(uid, _)| *uid != doc);
        // Neither starts what still waits, nor writes what is on its way.
        s.web.waiting.retain(|_, w| w.doc != doc || matches!(w.purpose, Purpose::Preview(_)));
        return Ok(json!({"allowed": []}));
    };
    no_host(s)?;
    sites.retain(|asked| all.iter().any(|c| site(&c.url).as_ref() == Ok(asked)));
    sites.sort_unstable();
    sites.dedup();
    s.web.allowed.extend(sites.iter().map(|site| (doc, site.clone())));
    let mut fetching = 0;
    for c in all.iter().filter(|c| c.refresh_on_open) {
        let first = c.table_id.is_some_and(|id| s.web.status.get(&(doc, id)).is_none_or(|st| st.refreshed.is_none()));
        if first && s.doc().is_ok_and(|d| can_refresh(s, d, c).is_ok()) {
            s.web.push_refresh(doc, c, false, false);
            fetching += 1;
        }
    }
    Ok(json!({"allowed": sites, "fetching": fetching}))
}

/// `data.webConnections`: the workbook's connections and how their refreshes went, and the last
/// preview.
pub(crate) fn list(s: &Session) -> Result<Json> {
    let d = s.doc()?;
    let connections: Vec<Json> =
        d.wb.web_connections
            .iter()
            .map(|c| {
                let (kind, page_table, occurrence) = match &c.format {
                    WebFormat::Html { table, occurrence } => ("html", Some(table.as_str()), Some(*occurrence)),
                    WebFormat::Csv => ("csv", None, None),
                    WebFormat::Json => ("json", None, None),
                };
                let table = c.table_id.and_then(|id| d.wb.sheets.iter().find_map(|sh| sh.tables.iter().find(|t| t.id == id).map(|t| (sh, t))));
                let status = c.table_id.and_then(|id| s.web.status.get(&(d.uid, id)));
                json!({
                    "name": c.name, "title": title(c), "url": c.url, "format": kind, "pageTable": page_table, "occurrence": occurrence,
                    "site": site(&c.url).ok(),
                    "sheet": table.map(|(sh, _)| sh.name.as_str()),
                    "table": table.map(|(_, t)| t.name.as_str()),
                    "range": table.map(|(_, t)| t.range.a1()),
                    "refreshEvery": c.interval_minutes, "refreshOnOpen": c.refresh_on_open,
                    "problem": (!has_table(d, c)).then_some(NO_TABLE_OF_ITS_OWN),
                    "allowed": s.web.is_allowed(d.uid, &c.url),
                    "refreshing": c.table_id.is_some_and(|id| s.web.refreshing(d.uid, id)),
                    "refreshedSecondsAgo": status.and_then(|st| st.refreshed).map(|at| ((s.web.now_ms - at) / 1000.0).max(0.0).floor()),
                    "error": status.and_then(|st| st.error.as_deref()),
                })
            })
            .collect();
    let mine = |purpose: fn(&Purpose) -> bool| s.web.waiting.values().any(|w| w.doc == d.uid && purpose(&w.purpose));
    let preview = s.web.previews.get(&d.uid).map(|p| match &p.found {
        Ok(found) => json!({"url": p.url, "site": site(&p.url).ok(), "found": found}),
        Err(e) => json!({"url": p.url, "site": site(&p.url).ok(), "error": e}),
    });
    Ok(json!({
        "canFetch": s.web.host,
        "connections": connections,
        "importing": mine(|p| matches!(p, Purpose::Import(_))),
        "previewing": mine(|p| matches!(p, Purpose::Preview(_))),
        "preview": preview,
    }))
}

/// `data.connectionProperties`: how often a connection refreshes, and whether on open.
pub(crate) fn properties(s: &mut Session, name: &str, every: Option<u32>, on_open: Option<bool>) -> Result<Json> {
    let mut changed = named(s.doc()?, name)?.clone();
    changed.interval_minutes = every.unwrap_or(changed.interval_minutes);
    changed.refresh_on_open = on_open.unwrap_or(changed.refresh_on_open);
    if let Some(why) = changed.problem() {
        return Err(other(format!("The connection can't be saved: {why}.")));
    }
    let answer = json!({"name": name, "refreshEvery": changed.interval_minutes, "refreshOnOpen": changed.refresh_on_open});
    if *named(s.doc()?, name)? != changed {
        crate::cmd::edit(s, |cx| {
            if let Some(c) = cx.wb.web_connections.iter_mut().find(|c| c.name == name) {
                *c = changed;
            }
            Ok(())
        })?;
    }
    Ok(answer)
}

/// `data.deleteConnection`: the table and its data stay.
pub(crate) fn delete(s: &mut Session, name: &str) -> Result<Json> {
    named(s.doc()?, name)?;
    crate::cmd::edit(s, |cx| {
        cx.wb.web_connections.retain(|c| c.name != name);
        Ok(Json::Null)
    })
}

/// Runs `f` without journaling the commands it runs: they are part of an import, whose address may
/// hold a key, and a script can't fetch.
fn unjournaled<R>(s: &mut Session, f: impl FnOnce(&mut Session) -> R) -> R {
    let nesting = s.journal_nesting;
    s.journal_nesting = nesting.saturating_add(1);
    let r = f(s);
    s.journal_nesting = nesting;
    r
}

/// `data.receiveWebData`: writes the response [`Session::deliver_web`] was given.
pub(crate) fn receive(s: &mut Session) -> Result<Json> {
    let (waiting, response) = s.web.arrived.take().ok_or_else(|| other("No web data has arrived."))?;
    unjournaled(s, |s| match &waiting.purpose {
        Purpose::Preview(_) => Ok(Json::Null),
        Purpose::Import(import) => apply::import(s, import, &response).map(|(table, r)| {
            s.web.imported(waiting.doc, table);
            r
        }),
        Purpose::Refresh { table, url, format, pivots, .. } => apply::refresh(s, *table, url, format, *pivots, &response),
    })
}

/// What a preview says about a response.
fn describe(url: &str, response: &WebResponse) -> std::result::Result<Json, String> {
    let kind = read::sniff(url, response);
    let shown = |data: &read::WebData| {
        let rows: Vec<Vec<String>> = data.rows.iter().take(PREVIEW.0).map(|r| r.iter().take(PREVIEW.1).map(|(v, _)| v.display()).collect()).collect();
        json!({"columns": data.columns.iter().take(PREVIEW.1).collect::<Vec<_>>(), "columnCount": data.columns.len(), "rowCount": data.rows.len(), "rows": rows})
    };
    let mut more = 0;
    let tables: Vec<Json> = if kind == "html" {
        let mut readable = read::page_tables(response)?.into_iter().filter_map(|t| read::page_data(&t).ok().map(|d| (t, d)));
        let tables = readable
            .by_ref()
            .take(PREVIEW_TABLES)
            .map(|(t, data)| {
                let mut table = shown(&data);
                table["name"] = json!(t.name);
                table["occurrence"] = json!(t.occurrence);
                table
            })
            .collect();
        more = readable.count();
        tables
    } else {
        let format = if kind == "csv" { WebFormat::Csv } else { WebFormat::Json };
        vec![shown(&read::read(response, &format, Default::default())?)]
    };
    if tables.is_empty() {
        return Err(read::NO_TABLE.into());
    }
    Ok(json!({"format": kind, "tables": tables, "more": more}))
}

impl WebState {
    /// A refresh of the table that is still on its way was asked for a connection it had before.
    fn imported(&mut self, doc: u64, table: u32) {
        self.waiting.retain(|_, w| w.doc != doc || !matches!(w.purpose, Purpose::Refresh { table: t, .. } if t == table));
        let now = self.now_ms;
        self.status.insert((doc, table), Status { attempted: now, refreshed: Some(now), error: None });
    }

    /// `attempted` stays, so the interval counts from one start to the next and doesn't drift by
    /// how long the site takes.
    fn refreshed(&mut self, doc: u64, table: u32) {
        let now = self.now_ms;
        let status = self.status.entry((doc, table)).or_default();
        (status.refreshed, status.error) = (Some(now), None);
    }
}

/// How a delivery ended, for the host to tell the person.
#[derive(Clone, Debug)]
pub struct Delivered {
    /// The workbook it was for ([`crate::DocState::uid`]).
    pub doc: u64,
    /// The connection's or import's name, as it can be shown; empty for a preview.
    pub name: String,
    /// The table a refresh was for.
    pub table: Option<u32>,
    /// The folders of the agent that asked for it: what it changed is that agent's change.
    pub agent: Option<Arc<AutomationRoots>>,
    /// It was a refresh by time, which the person didn't just ask for.
    pub timed: bool,
    /// The same failure as the refresh before had: already said.
    pub repeated: bool,
    /// The command's result, or why nothing was written.
    pub result: std::result::Result<Json, String>,
}

impl Session {
    /// The addresses to fetch now, each once. The host hands every one back with
    /// [`Session::deliver_web`], a failure included.
    pub fn take_web_jobs(&mut self) -> Vec<WebJob> {
        let mut jobs = std::mem::take(&mut self.web.queue);
        jobs.retain(|job| self.wants_web_job(job.id));
        jobs
    }

    /// Whether a job taken by the host is still wanted: its workbook is open.
    pub fn wants_web_job(&self, id: u64) -> bool {
        self.web.waiting.get(&id).is_some_and(|w| self.document_index(w.doc).is_some())
    }

    /// Whether a job is a look at an address (`data.webPreview`): what it brings is written nowhere,
    /// so it needn't wait for an edit in progress.
    pub fn is_web_look(&self, id: u64) -> bool {
        self.web.waiting.get(&id).is_some_and(|w| matches!(w.purpose, Purpose::Preview(_)))
    }

    /// Writes what a job brought into the workbook it was asked for, whichever is active, as one
    /// undo step; or keeps why it failed, with the workbook as it was. `None` when the job isn't
    /// wanted any more.
    pub fn deliver_web(&mut self, id: u64, fetched: std::result::Result<WebResponse, String>) -> Option<Delivered> {
        let wanted = self.wants_web_job(id);
        let waiting = self.web.waiting.remove(&id).filter(|_| wanted)?;
        let doc = waiting.doc;
        let fetched = fetched.and_then(|r| if r.body.len() > MAX_RESPONSE_BYTES { Err("the response is too large".into()) } else { Ok(r) });
        let (table, timed) = match &waiting.purpose {
            Purpose::Preview(url) => {
                let (found, response) = match fetched {
                    Ok(response) => (describe(url, &response), response),
                    Err(e) => (Err(e), WebResponse::default()),
                };
                let result = found.as_ref().map(|_| Json::Null).map_err(Clone::clone);
                self.web.previews.insert(doc, Preview { url: url.clone(), found, response });
                return Some(Delivered { doc, name: String::new(), table: None, agent: None, timed: false, repeated: false, result });
            }
            Purpose::Import(_) => (None, false),
            Purpose::Refresh { table, timed, .. } => (Some(*table), *timed),
        };
        let name = match &waiting.purpose {
            Purpose::Import(i) => site(&i.url).unwrap_or_default(),
            _ => self
                .document_index(doc)
                .and_then(|i| self.documents().get(i))
                .and_then(|d| d.wb.web_connections.iter().find(|c| c.table_id == table))
                .map(title)
                .unwrap_or_default(),
        };
        // Undoing or cancelling an open group would take the data back out unnoticed.
        let busy = self.groups.iter().any(|g| g.doc == doc);
        let fetched = fetched.and_then(|r| if busy { Err("the workbook was in the middle of another change".into()) } else { Ok(r) });
        let failed = |why: String| if table.is_some() { apply::refused(why) } else { apply::import_failed(why) }.to_string();
        let agent = waiting.agent.clone();
        let step = timed.then(|| self.take_timed_step(doc)).flatten();
        let result = fetched.map_err(failed).and_then(|response| {
            self.web.arrived = Some((waiting, response));
            let r = self.execute_in(Target::Doc(doc), "data.receiveWebData", json!({})).map_err(|e| e.to_string());
            self.web.arrived = None;
            r
        });
        let mut repeated = false;
        if let Some(table) = table {
            match &result {
                Ok(_) => self.web.refreshed(doc, table),
                Err(e) => {
                    let now = self.web.now_ms;
                    let status = self.web.status.entry((doc, table)).or_default();
                    // The next try is a whole interval away, also from one that took long to fail.
                    status.attempted = now;
                    repeated = status.error.as_ref() == Some(e);
                    status.error = Some(e.clone());
                }
            }
        }
        if let Some((before, step)) = step {
            self.put_timed_step(doc, &before, step);
        }
        Some(Delivered { doc, name, table, agent, timed, repeated, result })
    }

    /// Refreshes by time that follow each other are one undo step, from before the first. The last
    /// one's step is taken off before the next, so the history's limit doesn't count both and drop
    /// a step of the person's; with it, the workbook as it is now.
    fn take_timed_step(&mut self, doc: u64) -> Option<(Arc<Workbook>, Option<HistoryEntry>)> {
        let d = self.docs.iter_mut().find(|d| d.uid == doc)?;
        Some((d.wb.clone(), d.undo.pop_if(|step| step.label == TIMED_STEP)))
    }

    /// Puts the step back, or into the step of the refresh that changed the workbook since.
    fn put_timed_step(&mut self, doc: u64, before: &Arc<Workbook>, step: Option<HistoryEntry>) {
        let Some(d) = self.docs.iter_mut().find(|d| d.uid == doc) else { return };
        if Arc::ptr_eq(&d.wb, before) {
            d.undo.extend(step);
        } else if let Some(last) = d.undo.last_mut() {
            last.label = TIMED_STEP.into();
            if let Some(first) = step {
                (last.wb, last.selection) = (first.wb, first.selection);
                last.retained_bytes = crate::history_retained_bytes(&last.wb, &d.wb);
            }
        }
    }

    /// Queues the refreshes whose time has come in every open workbook, and returns how many
    /// milliseconds from now the next one is due; `None` when none is set to refresh by time and
    /// allowed. `now_ms` is any clock that doesn't go back. A failed refresh waits its whole
    /// interval too.
    pub fn tick_web(&mut self, now_ms: f64) -> Option<f64> {
        self.web.now_ms = now_ms;
        if !self.web.host {
            return None;
        }
        let mut next: Option<f64> = None;
        for d in &self.docs {
            if self.groups.iter().any(|g| g.doc == d.uid) {
                continue;
            }
            for c in d.wb.web_connections.iter().filter(|c| c.interval_minutes > 0) {
                let Some(id) = c.table_id else { continue };
                if !self.web.is_allowed(d.uid, &c.url) || !has_table(d, c) {
                    continue;
                }
                let every = f64::from(c.interval_minutes) * 60_000.0;
                let since = self.web.status.entry((d.uid, id)).or_insert(Status { attempted: now_ms, ..Status::default() }).attempted;
                let mut due = since + every - now_ms;
                if due <= 0.0 {
                    self.web.push_refresh(d.uid, c, true, false);
                    due = every;
                }
                next = Some(next.map_or(due, |n| n.min(due)));
            }
        }
        next
    }
}

/// `data.fromWeb` without an address: the dialog asks for one.
pub(crate) fn ask(s: &mut Session, p: &Json) -> Result<Json> {
    s.ui_requests.push(UiRequest::Dialog("fromWeb".into(), p.clone()));
    Ok(Json::Null)
}
