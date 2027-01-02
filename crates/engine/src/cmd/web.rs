//! Data › From Web and the web connections it saves: the commands over [`crate::web`].

use serde_json::Value as Json;

use super::{CommandSpec, bad, bool_param, cmd, has_doc, str_param};
use crate::web::{self, Import};
use crate::{Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        // Not journaled: a script can't run it, and the address may hold a key.
        CommandSpec {
            id: "data.fromWeb",
            label: "From Web",
            menu: &["Data", "Get & Transform Data"],
            shortcut: None,
            shortcut_mac: None,
            params: "{url: https address of a page with a table, CSV or JSON array of records, format?: \"html\" | \"csv\" | \"json\", table?: a page table's name (default: the first), occurrence?: which one of that name from 0, sheet?: the new sheet's name, into?: an existing table with the same columns to fill instead, name?: the connection's, refreshEvery?: minutes (default 0, off), refreshOnOpen?: bool} → {fetching}: the data arrives later as a table with a saved connection; follow it with data.webConnections. Page tables come in as text",
            enabled: has_doc,
            run: from_web,
            journal: false,
            undoable: true,
        },
        cmd!(query "data.webPreview", "Preview Web Data", [], None, "{url} → {fetching}: looks at what an address holds; data.webConnections returns it as `preview`", has_doc, preview),
        cmd!(
            query "data.webConnections",
            "Web Connections",
            [],
            None,
            "{} → {canFetch, connections: [{name, title, url, site, format, sheet, table, range, refreshEvery, refreshOnOpen, allowed, refreshing, refreshedSecondsAgo, error}], importing, previewing, preview}",
            has_doc,
            |s, _| web::list(s)
        ),
        // Like the import, what names a connection isn't journaled: a file may have named it after
        // its address.
        CommandSpec {
            journal: false,
            ..cmd!(
                "data.refreshConnection",
                "Refresh Web Connection",
                [],
                None,
                "{name} → {fetching}: fetches a web connection's data again; a failure keeps the table as it is",
                has_doc,
                |s, p| {
                    let name = name(p, "data.refreshConnection")?;
                    web::refresh(s, name)
                }
            )
        },
        CommandSpec {
            journal: false,
            ..cmd!(
                "data.connectionProperties",
                "Web Connection Properties",
                [],
                None,
                "{name, refreshEvery?: minutes while the workbook is open (0 is off), refreshOnOpen?: bool}",
                has_doc,
                properties
            )
        },
        cmd!(
            noundo "data.allowConnections",
            "Allow Web Connections",
            [],
            None,
            "{sites: [\"https://…\"]} or {allow: false} → {allowed: sites}: lets this workbook fetch from those of its connections' sites until it is closed, or takes it back; only for the person using the app",
            has_doc,
            allow
        ),
        CommandSpec {
            journal: false,
            ..cmd!("data.deleteConnection", "Delete Web Connection", [], None, "{name} (the table keeps its data)", has_doc, |s, p| {
                let name = name(p, "data.deleteConnection")?;
                web::delete(s, name)
            })
        },
        // Runs only while `Session::deliver_web` hands a response over; a command so that a failure
        // inside it leaves the workbook as it was, like any other.
        CommandSpec {
            id: "data.receiveWebData",
            label: "Refresh",
            menu: &[],
            shortcut: None,
            shortcut_mac: None,
            params: "{} writes web data that has just arrived; only the app runs it",
            enabled: |s| if s.web.has_arrived() { Ok(()) } else { Err("no web data has arrived".into()) },
            run: |s, _| web::receive(s),
            journal: false,
            undoable: true,
        },
    ]
}

fn name<'a>(p: &'a Json, cmd: &str) -> Result<&'a str> {
    str_param(p, "name").ok_or_else(|| bad(cmd, "missing `name`"))
}

/// Minutes between refreshes, if given: a whole number.
fn minutes(p: &Json, cmd: &str) -> Result<Option<u32>> {
    match p.get("refreshEvery") {
        None | Some(Json::Null) => Ok(None),
        Some(v) => match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
            Some(n) => Ok(Some(n)),
            None => Err(bad(cmd, "`refreshEvery` must be a whole number of minutes, 0 for never")),
        },
    }
}

fn from_web(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "data.fromWeb";
    let Some(url) = str_param(p, "url") else { return web::ask(s, p) };
    let format = match str_param(p, "format").map(str::to_ascii_lowercase).as_deref() {
        None => None,
        Some("html") => Some("html"),
        Some("csv") => Some("csv"),
        Some("json") => Some("json"),
        Some(_) => return Err(bad(C, "`format` must be \"html\", \"csv\" or \"json\"")),
    };
    let text = |key: &str| str_param(p, key).map(str::to_string);
    let into = match str_param(p, "into") {
        None => None,
        Some(name) => {
            let was = s.doc()?.wb.clone();
            let table = was.table(name).and_then(|(si, ti)| was.sheet(si)?.tables.get(ti));
            let id = table.ok_or_else(|| bad(C, "there is no table with the name in `into`"))?.id;
            Some(web::IntoTable { id, was })
        }
    };
    let import = Import {
        url: url.trim().to_string(),
        format,
        page_table: text("table"),
        occurrence: super::u32_param(p, "occurrence").unwrap_or(0),
        sheet: text("sheet"),
        into,
        name: text("name"),
        interval_minutes: minutes(p, C)?.unwrap_or(0),
        refresh_on_open: bool_param(p, "refreshOnOpen").unwrap_or(false),
    };
    web::import(s, import)
}

fn preview(s: &mut Session, p: &Json) -> Result<Json> {
    let url = str_param(p, "url").ok_or_else(|| bad("data.webPreview", "missing `url`"))?;
    web::preview(s, url.trim())
}

fn properties(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "data.connectionProperties";
    web::properties(s, name(p, C)?, minutes(p, C)?, bool_param(p, "refreshOnOpen"))
}

fn allow(s: &mut Session, p: &Json) -> Result<Json> {
    // Consent names its sites: nothing that wasn't shown to the person is allowed with the rest.
    let sites = p.get("sites").and_then(Json::as_array).map(|a| a.iter().filter_map(Json::as_str).map(str::to_string).collect());
    match (p.get("allow"), sites) {
        (Some(Json::Bool(false)), None) => web::allow(s, None),
        (None, Some(sites)) => web::allow(s, Some(sites)),
        _ => Err(bad("data.allowConnections", "give the `sites` to allow, or `allow`: false")),
    }
}
