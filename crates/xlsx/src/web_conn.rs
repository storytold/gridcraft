//! Saved web connections in `xl/connections.xml` (ECMA-376 Part 1, §18.13).
//!
//! Each [`WebConnection`] is one `<connection>` with a GridCraft extension that holds the format,
//! the page table and the worksheet table the connection fills, by the name the worksheet writes
//! (when a file has more than one table of that name, an open binds the connection to none of
//! them, with a warning). An HTML table or CSV connection GridCraft adds
//! whose address fits Excel's limits is also a standard one: a web query (`type="4"` with
//! `<webPr htmlTables="1">`) or a text source (`type="6"` with `<textPr>` and the
//! `<textFields>` Excel requires, MS-OI29500 2.1.836), with the refresh interval in minutes
//! (`interval`, left out when off) and refresh on open (`refreshOnLoad`). Everything else, a JSON
//! connection included, names no standard type: the extension holds its address and refresh
//! settings, so no other program refreshes it as something else. Every connection GridCraft adds
//! says `saveData`: the cells keep the last data, and the workbook works offline. One read from the
//! file keeps the `saveData` it had, off or left out (off by default) included, and its form: one
//! that was in GridCraft's own form only stays so through every save and edit
//! ([`WebConnection::extension_only`]), so a save never lets other programs refresh it, and a
//! standard one stays standard unless an edit takes its address past Excel's limits, when it is
//! written in GridCraft's own form only. So is a text source that asks for its file (`prompt`) when
//! it comes back from the native format, which does not hold that.
//!
//! Only a `<connection>` in the SpreadsheetML namespace with that extension in the GridCraft
//! namespace, every attribute its form needs and a complete address is read into the model. Every
//! other connection (a database query, the Data Model, another program's, one of ours that is
//! damaged, deleted (`deleted="1"`), from a newer build, past [`MAX_WEB_CONNECTIONS`], or with
//! settings that change what a refresh fetches or how it reads the response, such as Excel's
//! `<webPr><tables>` selection) is left as the file held it, and one of ours left so is counted in
//! a warning on open, unless it was deleted. When the file had a connections part and pass-through
//! keeps it, a save keeps its root element and each such `<connection>` byte for byte, ids
//! included; a UTF-16 part that a save changes is written as UTF-8, so these keep their XML, not
//! their bytes. The model's connections take the place of the ones read, where the first of them
//! was, each under the id it was read with while that is unique, since tables and query tables
//! refer to connections by id; a new connection takes an id that no connection in the file, a
//! removed one and one inside markup-compatibility content (`mc:AlternateContent`) included, and
//! no worksheet table the save writes or query table holds, a query table kept with a worksheet
//! included. One of ours without a usable id (none, not a number, or another connection's too)
//! is left as the file held it when it holds anything this build does not write, a `saveData`
//! that is not on included, which writing it anew would lose. When pass-through drops the part, a
//! save writes the model's connections anew and nothing else: one of ours whose `saveData` is
//! not on or that holds an element this build does not write is not read and lost on save, as is
//! every connection left unread, and one read loses the attributes this build does not write,
//! with a warning that counts each. A connection read and not changed is
//! written back byte for byte, with anything this build does not write (a description, Excel's
//! `background`, another program's extension), and so is one whose only change is the table it
//! fills, with `table` set to its written name, or left out when it fills none, so its form stays
//! as it was; a changed one is written
//! anew with the other attributes its `<connection>` had, and a save fails rather than drop
//! anything else from it, such as another program's extension. A part that would be left with no
//! connection, and nothing else in its root, is dropped with its relationship, as the schema needs
//! one. A save also fails on a
//! connection that
//! [`WebConnection::problem`] refuses, or on more than [`MAX_WEB_CONNECTIONS`], which a reopen
//! would not give back, and on removing a connection it read while a worksheet table or query
//! table the save writes still refers to its id, also when pass-through dropped the part or the
//! workbook went through the native format ([`Workbook::web_connections_read`]); a reference
//! the file already left dangling does not fail it.
//! Warnings and errors name a connection by its place in the list, never by its name, which may
//! hold an address.
//!
//! The reader matches elements and attributes by local name, so a GridCraft connection is read only
//! when its standard elements are in the SpreadsheetML namespace and the attributes read have no
//! prefix. Attribute values are read as an XML reader resolves them (`&#49;` is `1`), ids and
//! `deleted` included, and attributes carried onto a connection written anew go back as the file
//! wrote them.
//!
//! The design follows #1484 (setzor), which first kept From Web connections in this part.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use gridcraft_model::{MAX_WEB_CONNECTIONS, Preserved, PreservedPart, PreservedRel, WebConnection, WebFormat, Workbook};
use quick_xml::events::attributes::Attribute;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use crate::IoError;
use crate::package::{Rel, normalize};
use crate::passthrough::used_pivot_caches;
use crate::pivot_model::CT_CONNECTIONS;
use crate::read::Ctx;
use crate::sheet_write::{written, written_connection_id};
use crate::write::{NS_MAIN, Out, Rels, XML_DECL};
use crate::xml::{self, El, esc_attr};

const EXT_URI: &str = "{A8DD6010-3AD6-4AD6-81BC-61DC0A822334}";
const NS_GC: &str = "https://gridcraft.app/ns/spreadsheetml/2026/webconnection";
/// Longest `<webPr url>` Excel takes (MS-OI29500 2.1.837 b), in bytes, which is never fewer than
/// its characters.
const MAX_WEB_QUERY_URL: usize = 230;
/// Longest `<textPr sourceFile>` Excel takes (MS-OI29500 2.1.836 f), in bytes.
const MAX_SOURCE_FILE: usize = 218;

/// A GridCraft connection as the file holds it, with its worksheet table by name.
struct Saved {
    conn: WebConnection,
    table: Option<String>,
    /// It also holds an interval or refresh on open where its form does not read them (on the
    /// `<connection>` of one in GridCraft's own form, in the extension of a standard one): writing
    /// it anew would drop them.
    stray_timing: bool,
}

/// The GridCraft connection a `<connection>` holds: `c` has an extension in the GridCraft
/// namespace ([`scan`] checks that). `None` when an attribute its form needs is missing or does not
/// match its format, or the address is not complete: such a connection is kept as it is.
fn saved(c: &El) -> Option<Saved> {
    let gc = c.child("extLst")?.kids("ext").filter(|e| e.attr("uri") == Some(EXT_URI)).find_map(|e| e.child("webConnection"))?;
    let name = c.attr("name")?;
    let format = gc.attr("format")?;
    let timing = |e: &El| e.attr("interval").is_some() || e.attr("refreshOnLoad").is_some();
    let own_form = gc.attr("url").is_some();
    let (url, interval, refresh_on_open, stray_timing) = match gc.attr("url") {
        // GridCraft's own form: no standard type or source for another program to refresh.
        Some(url) => {
            if c.attr("type").is_some() || c.child("webPr").is_some() || c.child("textPr").is_some() {
                return None;
            }
            (url, gc.attr_u32("interval"), gc.flag("refreshOnLoad", false), timing(c))
        }
        None => {
            let url = match (format, c.attr("type")) {
                ("html", Some("4")) => c.child("webPr").filter(|w| w.flag("htmlTables", false))?.attr("url"),
                ("csv", Some("6")) => c.child("textPr").filter(|t| t.flag("comma", false))?.attr("sourceFile"),
                _ => None,
            }?;
            (url, c.attr_u32("interval"), c.flag("refreshOnLoad", false), timing(gc))
        }
    };
    let format = match format {
        "html" => WebFormat::Html { table: gc.attr("pageTable")?.to_string(), occurrence: gc.attr_u32("occurrence").unwrap_or(0) },
        "csv" => WebFormat::Csv,
        "json" => WebFormat::Json,
        _ => return None,
    };
    let mut conn = WebConnection {
        name: name.to_string(),
        url: url.to_string(),
        format,
        table_id: None,
        interval_minutes: interval.unwrap_or(0).min(WebConnection::MAX_INTERVAL_MINUTES),
        refresh_on_open,
        connection_id: c.attr_u32("id"),
        extension_only: false,
    };
    // It keeps the form the file gave it, whatever an edit makes of it. A text source that asks for
    // its file (`prompt` is on by default) is never written anew as a standard one, which would not
    // ask: the native format does not hold what the file said.
    conn.extension_only = own_form || c.child("textPr").is_some_and(|t| t.flag("prompt", true));
    // What a save would refuse is not read, so the reader and the writer agree.
    if conn.problem().is_some() {
        return None;
    }
    Some(Saved { conn, table: gc.attr("table").map(str::to_string), stray_timing })
}

/// The id of the worksheet table named `name`, ignoring ASCII case, or why there is none. Table
/// names are unique in a workbook (ECMA-376 §18.5.1.2 `displayName`), but a file can hold one
/// twice: which table a connection fills is not known then, so it is bound to none of them.
fn table_id(wb: &Workbook, name: &str) -> Result<u32, &'static str> {
    let mut named = wb.sheets.iter().flat_map(|s| s.tables.iter()).filter(|t| t.name.eq_ignore_ascii_case(name));
    match (named.next(), named.next()) {
        (Some(t), None) => Ok(t.id),
        (Some(_), Some(_)) => Err("more than one table has the name of the table it fills"),
        (None, _) => Err("the table it fills was not found"),
    }
}

/// Reads the workbook's GridCraft connections, each bound to the worksheet table it names. Runs
/// after the sheets, whose tables it looks up, and after pass-through, which says whether the
/// part is kept.
pub(crate) fn read(cx: &mut Ctx<'_>, wb: &mut Workbook, wb_rels: &[Rel]) {
    // The part pass-through keeps is read from the bytes it holds: a save compares the model with
    // those, and would take a connection that was not read for a removed one.
    let bytes = match kept_part(wb) {
        Some((_, q)) => q.data.clone(),
        None => {
            let Some(r) = wb_rels.iter().find(|r| r.kind == "connections" && !r.external) else { return };
            match cx.pkg.read(&r.target) {
                Ok(Some(bytes)) => Arc::from(bytes),
                Ok(None) => return,
                // The pivot caches read it first and said why: a failed read uses up what the
                // package may still unpack, so the error here can be another.
                Err(_) => return cx.warn("the workbook's data connections part could not be read, so any web connections in it were not read"),
            }
        }
    };
    let decoded = xml::to_utf8(&bytes);
    let Some(mut part) = std::str::from_utf8(&decoded).ok().and_then(scan) else { return };
    // Pass-through dropped the part (and said so): a save writes each connection anew, and leaves
    // out what it does not read. One whose settings change what a refresh does or keeps (a
    // `saveData` that is not on, an element this build does not write) is not read rather than
    // saved without them; other attributes this build does not write, such as a revision id, are
    // let go.
    let kept = kept_part(wb).is_some();
    let fate = if kept { "the file keeps them as they are" } else { "a save leaves them out, as the workbook's data connections part is not kept" };
    let (mut lost, mut stripped) = (0, 0);
    if !kept {
        for b in part.blocks.iter_mut().filter(|b| b.saved.is_some()) {
            if b.extras || b.save_data.is_some() {
                b.saved = None;
                part.read -= 1;
                lost += 1;
            } else if !b.carried.is_empty() {
                stripped += 1;
            }
        }
    }
    cap(&mut part);
    // Counted, not named: what such a connection holds is not known to be fit to show. These go in
    // even when the report is full, as they say what a save loses.
    let mut summary = |m: String| {
        if !cx.report.warnings.contains(&m) {
            cx.report.warnings.push(m);
        }
    };
    if lost > 0 {
        summary(format!("{lost} web connection(s) hold settings GridCraft can't write and were not read; {fate}"));
    }
    if stripped > 0 {
        summary(format!(
            "{stripped} web connection(s) lose attributes GridCraft doesn't write on save, as the workbook's data connections part is not kept"
        ));
    }
    if part.excess > 0 {
        let n = part.excess;
        summary(format!("{n} web connection(s) past the first {MAX_WEB_CONNECTIONS} were not read; {fate}"));
    }
    if part.unreadable > 0 {
        let n = part.unreadable;
        summary(format!("{n} web connection(s) could not be read, being damaged, from a newer GridCraft or changed by another program; {fate}"));
    }
    for s in part.blocks.into_iter().filter_map(|b| b.saved) {
        let mut conn = s.conn;
        // A connection that names no table, like a JSON feed not yet placed, fills none.
        if let Some(name) = s.table {
            match table_id(wb, &name) {
                Ok(id) => conn.table_id = Some(id),
                Err(why) => {
                    // By its place: a name may hold an address.
                    let n = wb.web_connections.len() + 1;
                    cx.warn(format!("web connection number {n}: {why}"));
                }
            }
        }
        wb.web_connections_read.extend(conn.connection_id);
        wb.web_connections.push(conn);
    }
}

/// Whether `c` fits Excel's standard web query or text source. A JSON connection never does: a
/// web query would fetch it as a page.
fn standard(c: &WebConnection) -> bool {
    match c.format {
        WebFormat::Html { .. } => c.url.len() <= MAX_WEB_QUERY_URL,
        WebFormat::Csv => c.url.len() <= MAX_SOURCE_FILE,
        WebFormat::Json => false,
    }
}

/// `saveData` as this build writes it on a connection it adds.
const SAVE_DATA: &str = " saveData=\"1\"";

/// The name of the worksheet table `c` fills as the file will hold it: the name its table is
/// written under ([`Out::written_tables`]), or `unresolved`, the table it named that the workbook
/// does not hold, while it is bound to no table.
fn destination<'a>(c: &WebConnection, names: &'a HashMap<u32, String>, unresolved: Option<&'a str>) -> Option<&'a str> {
    match c.table_id {
        Some(id) => names.get(&id).map(String::as_str),
        None => unresolved,
    }
}

/// Appends one `<connection>`. `own_ns` declares SpreadsheetML on it, for a kept part whose root
/// has a prefix and so may not make SpreadsheetML the default namespace. `carried` holds its
/// `saveData` ([`SAVE_DATA`] for a new connection, the file's own for one read from it) and the
/// attributes, as written, that the file's connection had and this build does not write. `table`
/// is the worksheet table it fills ([`destination`]).
fn connection_xml(out: &mut String, c: &WebConnection, id: u32, own_ns: bool, carried: &str, table: Option<&str>) {
    let ns = if own_ns { format!(" xmlns=\"{NS_MAIN}\"") } else { String::new() };
    let _ = write!(out, "<connection{ns} id=\"{id}\" name=\"{}\"", esc_attr(&c.name));
    let interval = c.interval_minutes.min(WebConnection::MAX_INTERVAL_MINUTES);
    let url = esc_attr(&c.url);
    // A connection read in GridCraft's own form stays so: only a new one is made a standard source.
    let standard_form = standard(c) && !c.extension_only;
    if standard_form {
        // §18.13.1 `type`: 4 is a web query, 6 a text-based source.
        let kind = if c.format == WebFormat::Csv { 6 } else { 4 };
        let _ = write!(out, " type=\"{kind}\"");
    }
    out.push_str(" refreshedVersion=\"6\"");
    if standard_form && interval > 0 {
        let _ = write!(out, " interval=\"{interval}\"");
    }
    if standard_form && c.refresh_on_open {
        out.push_str(" refreshOnLoad=\"1\"");
    }
    let _ = write!(out, "{carried}>");
    let format = match &c.format {
        WebFormat::Html { .. } => "html",
        WebFormat::Csv => "csv",
        WebFormat::Json => "json",
    };
    match (&c.format, standard_form) {
        (WebFormat::Html { .. }, true) => {
            let _ = write!(out, "<webPr url=\"{url}\" htmlTables=\"1\"/>");
        }
        (WebFormat::Csv, true) => {
            // UTF-8, comma-delimited, no file prompt on refresh (`prompt` and `tab` are on by
            // default), and one general column: Excel requires `<textFields>`.
            let _ = write!(
                out,
                "<textPr prompt=\"0\" codePage=\"65001\" sourceFile=\"{url}\" tab=\"0\" comma=\"1\"><textFields count=\"1\"><textField/></textFields></textPr>"
            );
        }
        _ => {}
    }
    let _ = write!(out, "<extLst><ext uri=\"{EXT_URI}\" xmlns:gc=\"{NS_GC}\"><gc:webConnection format=\"{format}\"");
    if !standard_form {
        let _ = write!(out, " url=\"{url}\"");
        if interval > 0 {
            let _ = write!(out, " interval=\"{interval}\"");
        }
        if c.refresh_on_open {
            out.push_str(" refreshOnLoad=\"1\"");
        }
    }
    if let Some(name) = table {
        let _ = write!(out, " table=\"{}\"", esc_attr(name));
    }
    if let WebFormat::Html { table, occurrence } = &c.format {
        let _ = write!(out, " pageTable=\"{}\" occurrence=\"{occurrence}\"", esc_attr(table));
    }
    out.push_str("/></ext></extLst></connection>");
}

/// The id each of `conns` is written under: the one it was read with while no connection in
/// `taken` or before it holds that, else the lowest id that none of these and nothing in
/// `reserved` holds. `reserved` is what a new connection must not take, as something may still
/// refer to it: the ids of the file's connections that were read, removed ones included, and the
/// ids worksheet tables and query tables refer to. `None` when ids run out.
fn ids(conns: &[WebConnection], taken: &HashSet<u32>, reserved: &HashSet<u32>) -> Option<Vec<u32>> {
    let mut used = taken.clone();
    let kept: Vec<Option<u32>> = conns.iter().map(|c| c.connection_id.filter(|&id| id > 0 && used.insert(id))).collect();
    used.extend(reserved);
    let mut next = 1u32;
    let mut out = Vec::with_capacity(kept.len());
    for id in kept {
        let id = match id {
            Some(id) => id,
            None => {
                while used.contains(&next) {
                    next = next.checked_add(1)?;
                }
                used.insert(next);
                next
            }
        };
        out.push(id);
    }
    Some(out)
}

/// Whether a relationship type is of `kind` (its last segment, in any case).
fn is_kind(rel_type: &str, kind: &str) -> bool {
    rel_type.rsplit('/').next().is_some_and(|k| k.eq_ignore_ascii_case(kind))
}

/// The connection ids worksheet tables, query tables and kept PivotTables refer to as a save writes
/// them (a table it leaves out refers to nothing): an XML table's or a query table's own, the one
/// its query table part names, which a table need not repeat, the one each query table part kept
/// with a worksheet, which the worksheet relates to directly, names, and the one each kept pivot
/// cache that a save writes names in its `cacheSource`. A kept part is
/// read in whatever encoding the file saved it; its bytes are not changed.
fn table_refs(wb: &Workbook) -> HashSet<u32> {
    let caches = wb.preserved.as_deref().into_iter().flat_map(|p| {
        // A cache no kept PivotTable uses any more is not written, so it holds on to nothing.
        let used = used_pivot_caches(wb, p);
        let parts = parts_by_name(p);
        let rels = p.rels.iter().filter(move |r| !r.external && is_kind(&r.rel_type, "pivotCacheDefinition") && used.contains(&normalize(&r.target)));
        rels.filter_map(move |r| parts.get(&normalize(&r.target)).copied())
            .filter_map(|q| xml::first_start(&xml::to_utf8(&q.data), "cacheSource").and_then(|e| e.attr_u32("connectionId")))
    });
    sheet_refs(wb).chain(caches).collect()
}

/// The connection ids the model connection must not take when the Data Model's writer adds it:
/// those of the web connections, which the connections part may not hold yet, those a web
/// connection was read under, and those a table or query table refers to. Any of these may be in
/// use while the workbook keeps no connections part.
pub(crate) fn held_ids(wb: &Workbook) -> HashSet<u32> {
    let web = wb.web_connections.iter().filter_map(|c| c.connection_id);
    web.chain(wb.web_connections_read.iter().copied()).chain(sheet_refs(wb)).collect()
}

/// The part of [`table_refs`] that worksheets hold: every id but those of pivot caches.
fn sheet_refs(wb: &Workbook) -> impl Iterator<Item = u32> + '_ {
    let query = |q: &[u8]| xml::first_start(&xml::to_utf8(q), "queryTable").and_then(|e| e.attr_u32("connectionId"));
    let tables = wb.sheets.iter().flat_map(|s| s.tables.iter()).filter(|t| written(t));
    let tables = tables.flat_map(move |t| written_connection_id(t).into_iter().chain(t.query_table.as_deref().and_then(|q| query(q.as_bytes()))));
    let kept = wb.sheets.iter().filter_map(|s| s.preserved.as_deref()).flat_map(move |p| {
        let parts = parts_by_name(p);
        let rels = p.rels.iter().filter(|r| !r.external && is_kind(&r.rel_type, "queryTable"));
        rels.filter_map(move |r| parts.get(&normalize(&r.target)).copied()).filter_map(move |q| query(&q.data))
    });
    tables.chain(kept)
}

/// The kept parts by normalized name, the first of a name, so that following many relationships
/// does not search every part for each.
fn parts_by_name(p: &Preserved) -> HashMap<String, &PreservedPart> {
    let mut parts = HashMap::with_capacity(p.parts.len());
    for part in &p.parts {
        parts.entry(normalize(&part.name)).or_insert(part);
    }
    parts
}

/// The connections part of a workbook whose file had none. `names` holds the name each worksheet
/// table was written under, by its id.
fn part(wb: &Workbook, names: &HashMap<u32, String>) -> Vec<u8> {
    let mut x = format!("{XML_DECL}<connections xmlns=\"{NS_MAIN}\">");
    // Ids can't run out among the model's own connections and what its sheets refer to.
    let ids = ids(&wb.web_connections, &HashSet::new(), &table_refs(wb)).unwrap_or_default();
    for (c, &id) in wb.web_connections.iter().zip(&ids) {
        connection_xml(&mut x, c, id, false, SAVE_DATA, destination(c, names, None));
    }
    x.push_str("</connections>");
    x.into_bytes()
}

/// Refuses a workbook with a connection that a reopen would not give back, or more than a reopen
/// reads, so a save never loses one silently. Names a connection by its place in the list: a name
/// may hold an address.
fn check(wb: &Workbook) -> Result<(), IoError> {
    if wb.web_connections.len() > MAX_WEB_CONNECTIONS {
        return Err(IoError::Format(format!("a workbook can't hold more than {MAX_WEB_CONNECTIONS} web connections")));
    }
    for (i, c) in wb.web_connections.iter().enumerate() {
        if let Some(why) = c.problem() {
            let n = i + 1;
            return Err(IoError::Format(format!("web connection number {n} can't be saved: {why}")));
        }
    }
    Ok(())
}

/// What a save does with the connections part the file had.
#[derive(Debug, PartialEq)]
enum Kept {
    /// Writes it back unchanged.
    Unchanged,
    /// Writes these bytes in its place.
    Merged(Vec<u8>),
    /// Leaves it out with its relationship: it would hold no connection.
    Dropped,
}

/// Whether a save leaves the file's connections part out, as it would hold no connection.
pub(crate) fn drops_part(wb: &Workbook) -> bool {
    // Only the model's own connections name a table, and with one the part is not empty.
    let drops = |q: &PreservedPart| matches!(merge(&q.data, wb, &HashMap::new()), Ok(Kept::Dropped));
    wb.web_connections.is_empty() && kept_part(wb).is_some_and(|(_, q)| drops(q))
}

/// Writes the model's web connections, after the worksheets, whose tables they name as written: in
/// the connections part the file had, which pass-through wrote as the file held it, or else in a
/// part of their own. An error when a connection can't be saved as it is.
pub(crate) fn write(wb: &Workbook, out: &mut Out, wb_rels: &mut Rels) -> Result<(), IoError> {
    check(wb)?;
    let Some((_, kept)) = kept_part(wb) else {
        // One read from the file and removed since must not leave anything that uses it pointing
        // at nothing.
        let live: HashSet<u32> = wb.web_connections.iter().filter_map(|c| c.connection_id).collect();
        removed_in_use(wb, wb.web_connections_read.iter().copied(), &live)?;
        if !wb.web_connections.is_empty() {
            let path = out.kept.claim("xl/connections.xml");
            let data = part(wb, &out.written_tables);
            out.part(&path, Some(CT_CONNECTIONS), data);
            wb_rels.add("connections", path.strip_prefix("xl/").unwrap_or(&path));
        }
        return Ok(());
    };
    if let Kept::Merged(data) = merge(&kept.data, wb, &out.written_tables)? {
        let Some(name) = out.kept.connections.take() else {
            return Err(IoError::Format("the workbook's data connections part was not written, so its web connections can't be saved".into()));
        };
        out.replace(&name, data);
    }
    Ok(())
}

/// Refuses a save when a connection read from the file under one of `read`, and not `live` any
/// more, is still used by a table, query table or kept PivotTable, which would point at nothing.
/// A reference the file already left dangling is not this save's doing.
fn removed_in_use(wb: &Workbook, read: impl Iterator<Item = u32>, live: &HashSet<u32>) -> Result<(), IoError> {
    let removed: Vec<u32> = read.filter(|id| !live.contains(id)).collect();
    if removed.is_empty() {
        return Ok(());
    }
    let refs = table_refs(wb);
    if removed.iter().any(|id| refs.contains(id)) {
        return Err(IoError::Format(
            "a web connection that was removed is still used by a table, query table or PivotTable; unlink it from the connection first, then remove the connection"
                .into(),
        ));
    }
    Ok(())
}

/// The file's connections part that pass-through keeps, with its relationship.
pub(crate) fn kept_part(wb: &Workbook) -> Option<(&PreservedRel, &PreservedPart)> {
    kept_part_in(wb.preserved.as_deref()?)
}

/// The connections part in `p`, with its relationship: the Data Model's connection goes in it too,
/// whatever its name.
pub(crate) fn kept_part_in(p: &Preserved) -> Option<(&PreservedRel, &PreservedPart)> {
    let mut rels = p.rels.iter().filter(|r| !r.external && is_kind(&r.rel_type, "connections"));
    // A relationship whose part was not kept is not written either.
    rels.find_map(|r| {
        let target = normalize(&r.target);
        Some((r, p.parts.iter().find(|q| normalize(&q.name) == target)?))
    })
}

/// One `<connection>` child of the root that the model reads, as byte offsets, with its id and what
/// it holds; `saved` is `None` when it turned out to be left unread after all.
struct Block {
    start: usize,
    stop: usize,
    id: Option<u32>,
    saved: Option<Saved>,
    /// It holds something this build does not write, beyond `carried`: writing it anew would
    /// lose that.
    extras: bool,
    /// The attributes of its `<connection>` this build does not write, as ` name="value"`.
    carried: String,
    /// Its `saveData` as written when that is not on, or "" when it has none (off by default):
    /// `None` when it is on, as this build writes it.
    save_data: Option<String>,
    /// The start tag of the GridCraft `webConnection` [`saved`] reads, as byte offsets.
    gc: Option<(usize, usize)>,
}

/// A connections part as [`scan`] found it.
struct Part {
    /// The root's start tag.
    root: usize,
    blocks: Vec<Block>,
    /// The other `<connection>` children, which are kept as they are, and the ids of those that have
    /// one: a file may hold millions, so no more than that is kept of each.
    others: usize,
    other_ids: Vec<u32>,
    /// The root's end tag, start to end; `None` for a self-closing root.
    end: Option<(usize, usize)>,
    /// The root's name has a prefix (`<x:connections>`).
    prefixed: bool,
    /// Connections the model reads (at most [`MAX_WEB_CONNECTIONS`]).
    read: usize,
    /// GridCraft connections past that, kept as they are.
    excess: usize,
    /// GridCraft connections, not deleted, that are not read for another reason: kept as they are.
    unreadable: usize,
    /// The root holds an element other than a `<connection>`, such as an `mc:AlternateContent`
    /// whose fallback holds one: a save keeps the part for it.
    other: bool,
    /// The ids of the `<connection>` elements inside such content, which is kept as it is: a new
    /// connection must not take one.
    nested: Vec<u32>,
}

/// Where an open element sits: the path to a GridCraft extension or to the source a connection
/// fetches, or elsewhere.
#[derive(Clone, Copy, PartialEq)]
enum Level {
    Root,
    Connection,
    WebPr,
    TextPr,
    TextFields,
    TextField,
    ExtLst,
    Ext,
    Gc,
    Other,
}

/// The `<connection>` being scanned: where it starts, its id, whether its GridCraft extension holds
/// a `webConnection` in the GridCraft namespace, whether it holds anything [`saved`] would
/// misread (one in another namespace, a standard element in another namespace or an attribute it
/// reads with a prefix), whether Excel marked it deleted, whether it holds a setting that changes
/// what a refresh fetches or how it reads the response that [`saved`] does not read, the
/// attributes of its own that this build does not write, and whether it holds anything else this
/// build does not write.
struct Open {
    start: usize,
    id: Option<u32>,
    ours: bool,
    other: bool,
    deleted: bool,
    unsupported: bool,
    carried: String,
    save_data: Option<String>,
    extras: bool,
    gc: Option<(usize, usize)>,
}

/// The attributes of a `<connection>` this build writes, so a connection written anew keeps them.
const CONNECTION_ATTRS: [&str; 7] = ["id", "name", "type", "refreshedVersion", "interval", "refreshOnLoad", "saveData"];
/// The attributes of the GridCraft `webConnection`. Another one may come from a newer build and
/// change what a refresh does.
const GC_ATTRS: [&str; 7] = ["format", "url", "interval", "refreshOnLoad", "table", "pageTable", "occurrence"];

/// An xsd:boolean, read as [`El::flag`] reads it.
fn truth(v: &str) -> Option<bool> {
    match v.trim() {
        "1" | "true" | "on" | "t" => Some(true),
        "0" | "false" | "off" | "f" => Some(false),
        _ => None,
    }
}

/// An attribute's value as [`xml::parse`] reads it, references resolved, so `id="&#49;"` and
/// `id="1"` are the same id here and in [`saved`].
pub(crate) fn value(a: &Attribute<'_>) -> String {
    a.normalized_value(XmlVersion::Explicit1_0).map_or_else(|_| a.value.to_string(), Cow::into_owned)
}

/// The attribute `a` as the file wrote it, after a space. A value that holds a `"` was in single
/// quotes, so it holds none of those: escaping it instead could make it six times as long.
fn as_written(a: &Attribute<'_>) -> String {
    let key: &str = a.key.as_ref();
    let quote = if a.value.contains('"') { '\'' } else { '"' };
    format!(" {key}={quote}{}{quote}", a.value)
}

/// The attributes of `e` but namespace declarations, by qualified name, with their values read.
fn plain_attrs(e: &BytesStart<'_>) -> Vec<(String, String)> {
    e.attributes()
        .with_checks(false)
        .flatten()
        .filter_map(|a| {
            let key: &str = a.key.as_ref();
            (key != "xmlns" && !key.starts_with("xmlns:")).then(|| (key.to_string(), value(&a)))
        })
        .collect()
}

/// Marks what the element `e`, at `level` under `parent` in the connection `o`, holds beyond what
/// this build writes: `unsupported` when it changes the source or how it is read, else `extras`.
fn classify(o: &mut Open, parent: Option<Level>, level: Level, e: &BytesStart<'_>) {
    let attrs = plain_attrs(e);
    let only = |known: &[&str]| attrs.iter().all(|(k, _)| known.contains(&k.as_str()));
    match (parent, level) {
        (_, Level::Connection) => {
            for (k, v) in &attrs {
                match k.as_str() {
                    // Excel keeps a deleted connection that something still refers to: it stays inert.
                    "deleted" if truth(v) == Some(true) => o.deleted = true,
                    // The definition comes from a connection file.
                    "sourceFile" | "odcFile" => o.unsupported = true,
                    _ => {}
                }
            }
            // The rest (a description, `background`, a revision id and the prefixes they use)
            // goes back on the connection when it is written anew, as the file wrote it. The
            // default namespace is the writer's to declare.
            for a in e.attributes().with_checks(false).flatten() {
                let key: &str = a.key.as_ref();
                if key == "saveData" {
                    // Kept as the file wrote it unless it is on, as this build writes it.
                    o.save_data = (truth(&value(&a)) != Some(true)).then(|| as_written(&a));
                } else if key != "xmlns" && !CONNECTION_ATTRS.contains(&key) {
                    o.carried.push_str(&as_written(&a));
                }
            }
        }
        // Excel's own table selection (`<tables>`), POST data, XML or preformatted import and the
        // like: a refresh here would read the page differently.
        (_, Level::WebPr) => o.unsupported |= !only(&["url", "htmlTables"]),
        // UTF-8, comma-delimited only, as this build writes it; `tab` is on by default.
        (_, Level::TextPr) => {
            let fits = |k: &str, v: &str| match k {
                "prompt" | "sourceFile" | "comma" => true,
                "codePage" => v.trim() == "65001",
                "tab" => truth(v) == Some(false),
                "delimited" => truth(v) == Some(true),
                _ => false,
            };
            let has = |k: &str| attrs.iter().any(|(key, _)| key == k);
            o.unsupported |= !has("tab") || !has("codePage") || !attrs.iter().all(|(k, v)| fits(k, v));
            // This build writes no prompt for a file on refresh; one that asks (`prompt` is on by
            // default) keeps that only as the file held it.
            o.extras |= !attrs.iter().any(|(k, v)| k == "prompt" && truth(v) == Some(false));
        }
        (_, Level::TextFields) => o.unsupported |= !only(&["count"]),
        (_, Level::TextField) => o.unsupported |= !attrs.iter().all(|(k, v)| k == "type" && v.trim() == "general"),
        (_, Level::ExtLst) => o.extras |= !attrs.is_empty(),
        (_, Level::Ext) => o.extras |= !only(&["uri"]),
        (_, Level::Gc) => o.unsupported |= !only(&GC_ATTRS),
        // Another program's extension.
        (Some(Level::ExtLst), _) => o.extras = true,
        // Anything else in a connection or its source (`dbPr`, `parameters`, a `textPr`'s field
        // settings, a second element in our extension) or in our `webConnection`.
        (Some(Level::Connection | Level::WebPr | Level::TextPr | Level::TextFields | Level::TextField | Level::Ext | Level::Gc), _) => {
            o.unsupported = true
        }
        // Inside another program's extension, already marked.
        _ => {}
    }
}

pub(crate) fn attr(e: &BytesStart<'_>, key: &str) -> Option<String> {
    e.attributes().with_checks(false).flatten().find(|a| a.key.as_ref() == key).map(|a| value(&a))
}

/// The attributes [`saved`] reads, by local name: an `El` drops prefixes, so `o:type` would read as
/// `type`.
const READ_ATTRS: [&str; 14] = [
    "id",
    "name",
    "type",
    "interval",
    "refreshOnLoad",
    "url",
    "htmlTables",
    "sourceFile",
    "comma",
    "uri",
    "format",
    "table",
    "pageTable",
    "occurrence",
];

/// Whether `e` has an attribute with a prefix, a namespace declaration aside, that [`saved`] would
/// read as one of its own.
fn prefixed_read_attr(e: &BytesStart<'_>) -> bool {
    e.attributes().with_checks(false).flatten().any(|a| {
        let key: &str = a.key.as_ref();
        key.split_once(':').is_some_and(|(prefix, local)| prefix != "xmlns" && READ_ATTRS.contains(&local))
    })
}

/// The namespace declarations in force, by prefix ("" for the default) with the innermost last, so
/// that a lookup does not search them all. A file may declare any number, so one is held only when
/// it is of a namespace [`scan`] looks for or hides one that is.
#[derive(Default)]
struct Namespaces(HashMap<String, Vec<Option<&'static str>>>);

impl Namespaces {
    /// Puts the declarations on `e` in force; returns the prefixes of those held for
    /// [`Self::close`].
    fn open(&mut self, e: &BytesStart<'_>) -> Vec<String> {
        let mut prefixes = vec![];
        for a in e.attributes().with_checks(false).flatten() {
            let key: &str = a.key.as_ref();
            let Some(prefix) = (if key == "xmlns" { Some("") } else { key.strip_prefix("xmlns:") }) else { continue };
            let uri = value(&a);
            let known = [NS_MAIN, NS_GC].into_iter().find(|ns| *ns == uri);
            if known.is_some() || self.0.contains_key(prefix) {
                self.0.entry(prefix.to_string()).or_default().push(known);
                prefixes.push(prefix.to_string());
            }
        }
        prefixes
    }

    /// Ends the declarations of an element that declared `prefixes`.
    fn close(&mut self, prefixes: &[String]) {
        for prefix in prefixes {
            if let Some(uris) = self.0.get_mut(prefix) {
                uris.pop();
                if uris.is_empty() {
                    self.0.remove(prefix);
                }
            }
        }
    }

    /// The namespace `prefix` stands for, when it is one [`scan`] looks for.
    fn get(&self, prefix: &str) -> Option<&'static str> {
        self.0.get(prefix).and_then(|uris| *uris.last()?)
    }
}

/// Ends the `<connection>` at `stop` and reads it when it holds a GridCraft extension.
fn close(part: &mut Part, text: &str, open: Open, stop: usize) {
    let owned = open.ours && !open.deleted;
    let found = if owned && !open.other && !open.unsupported {
        text.get(open.start..stop).and_then(|t| xml::parse(t.as_bytes()).ok()).and_then(|c| saved(&c))
    } else {
        None
    };
    let Some(found) = found else {
        part.unreadable += usize::from(owned);
        part.others += 1;
        part.other_ids.extend(open.id);
        return;
    };
    part.read += 1;
    let extras = open.extras || found.stray_timing;
    let block =
        Block { start: open.start, stop, id: open.id, saved: Some(found), extras, carried: open.carried, save_data: open.save_data, gc: open.gc };
    part.blocks.push(block);
}

/// Leaves unread a connection with settings or attributes this build does not write, or a `saveData`
/// that is not on, whose id is missing, not a number or another connection's too: a save would
/// have to write it anew under another id, losing them.
fn settle(part: &mut Part) {
    let mut count: HashMap<u32, usize> = HashMap::new();
    if part.blocks.is_empty() {
        return;
    }
    for id in part.blocks.iter().filter_map(|b| b.id).chain(part.other_ids.iter().copied()) {
        *count.entry(id).or_default() += 1;
    }
    for b in &mut part.blocks {
        let unique = b.id.is_some_and(|id| id > 0 && count.get(&id) == Some(&1));
        if b.saved.is_some() && (b.extras || !b.carried.is_empty() || b.save_data.is_some()) && !unique {
            b.saved = None;
            part.read -= 1;
            part.unreadable += 1;
        }
    }
}

/// Leaves unread the connections past the first [`MAX_WEB_CONNECTIONS`] of those still read, so
/// one left unread for another reason takes no place. Runs after every other reason is settled.
fn cap(part: &mut Part) {
    for b in part.blocks.iter_mut().filter(|b| b.saved.is_some()).skip(MAX_WEB_CONNECTIONS) {
        b.saved = None;
        part.read -= 1;
        part.excess += 1;
    }
}

/// Finds the root, a SpreadsheetML `<connections>`, its `<connection>` children in that namespace,
/// and reads the GridCraft ones. Namespaces are resolved by prefix, so an extension that uses the
/// GridCraft element names in another namespace is not read. `None` when the XML is damaged or
/// the root is something else.
fn scan(text: &str) -> Option<Part> {
    // The reader skips a second byte order mark without counting it, so its offsets would be off.
    if text.starts_with('\u{feff}') {
        return None;
    }
    let mut reader = Reader::from_str(text);
    let mut part = Part {
        root: 0,
        blocks: vec![],
        others: 0,
        other_ids: vec![],
        end: None,
        prefixed: false,
        read: 0,
        excess: 0,
        unreadable: 0,
        other: false,
        nested: vec![],
    };
    let mut namespaces = Namespaces::default();
    // The prefixes each open element declares, and its level.
    let mut stack: Vec<(Vec<String>, Level)> = vec![];
    let mut open: Option<Open> = None;
    loop {
        let start = usize::try_from(reader.buffer_position()).ok()?;
        let (e, empty) = match reader.read_event().ok()? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(_) => {
                let stop = usize::try_from(reader.buffer_position()).ok()?;
                let (declared, level) = stack.pop()?;
                namespaces.close(&declared);
                match level {
                    Level::Root => {
                        part.end = Some((start, stop));
                        settle(&mut part);
                        return Some(part);
                    }
                    Level::Connection => close(&mut part, text, open.take()?, stop),
                    _ => {}
                }
                continue;
            }
            Event::Eof => return None,
            Event::Decl(_) | Event::DocType(_) => continue,
            // Layout between a connection's elements is not kept; anything else in one is.
            Event::Text(_) => {
                let stop = usize::try_from(reader.buffer_position()).ok()?;
                if let Some(o) = open.as_mut() {
                    o.extras |= !text.get(start..stop).is_some_and(|t| t.trim().is_empty());
                }
                continue;
            }
            _ => {
                if let Some(o) = open.as_mut() {
                    o.extras = true;
                }
                continue;
            }
        };
        // Nesting is capped as `xml::parse` caps it.
        if stack.len() >= xml::MAX_DEPTH {
            return None;
        }
        let declared = namespaces.open(&e);
        let qname = e.name();
        let qname: &str = qname.as_ref();
        let (prefix, local) = qname.split_once(':').unwrap_or(("", qname));
        let ns = namespaces.get(prefix);
        let parent = stack.last().map(|s| s.1);
        let level = match (parent, local, ns) {
            (None, "connections", Some(NS_MAIN)) => {
                part.root = start;
                part.prefixed = !prefix.is_empty();
                Level::Root
            }
            (None, ..) => return None,
            (Some(Level::Root), "connection", Some(NS_MAIN)) => {
                let id = attr(&e, "id").and_then(|v| v.trim().parse().ok());
                let (carried, save_data) = (String::new(), Some(String::new()));
                let (ours, other, deleted, unsupported, extras, gc) = (false, false, false, false, false, None);
                open = Some(Open { start, id, ours, other, deleted, unsupported, carried, save_data, extras, gc });
                Level::Connection
            }
            (Some(Level::Root), ..) => {
                part.other = true;
                Level::Other
            }
            // A connection in content around the root's own, such as an `mc:AlternateContent`.
            (Some(Level::Other), "connection", _) if open.is_none() => {
                part.nested.extend(attr(&e, "id").and_then(|v| v.trim().parse::<u32>().ok()));
                Level::Other
            }
            (Some(Level::Connection), "extLst", Some(NS_MAIN)) => Level::ExtLst,
            (Some(Level::Connection), "webPr", Some(NS_MAIN)) => Level::WebPr,
            (Some(Level::Connection), "textPr", Some(NS_MAIN)) => Level::TextPr,
            (Some(Level::TextPr), "textFields", Some(NS_MAIN)) => Level::TextFields,
            (Some(Level::TextFields), "textField", Some(NS_MAIN)) => Level::TextField,
            (Some(Level::ExtLst), "ext", Some(NS_MAIN)) if attr(&e, "uri").as_deref() == Some(EXT_URI) => Level::Ext,
            (Some(Level::Ext), "webConnection", ns) => {
                let stop = usize::try_from(reader.buffer_position()).ok()?;
                if let Some(o) = open.as_mut() {
                    if ns == Some(NS_GC) {
                        o.ours = true
                    } else {
                        o.other = true
                    }
                    // The first is the one [`saved`] reads.
                    o.gc.get_or_insert((start, stop));
                }
                Level::Gc
            }
            _ => Level::Other,
        };
        // [`saved`] reads the connection as an `El`, which drops namespaces: a connection whose
        // standard elements come in another namespace, or whose attributes it reads have a prefix,
        // is left as the file held it.
        if let Some(o) = open.as_mut() {
            let foreign = match parent {
                Some(Level::Connection) => matches!(local, "webPr" | "textPr" | "extLst") && ns != Some(NS_MAIN),
                Some(Level::ExtLst) => local == "ext" && ns != Some(NS_MAIN),
                _ => false,
            };
            let read = level == Level::Connection
                || matches!(
                    (parent, local),
                    (Some(Level::Connection), "webPr" | "textPr") | (Some(Level::ExtLst), "ext") | (Some(Level::Ext), "webConnection")
                );
            if foreign || (read && prefixed_read_attr(&e)) {
                o.other = true;
            }
            classify(o, parent, level, &e);
        }
        if !empty {
            stack.push((declared, level));
            continue;
        }
        namespaces.close(&declared);
        let stop = usize::try_from(reader.buffer_position()).ok()?;
        match level {
            // A self-closing root holds no connection.
            Level::Root => return Some(part),
            Level::Connection => close(&mut part, text, open.take()?, stop),
            _ => {}
        }
    }
}

/// The file's connections part with the model's connections in place of the ones read from it.
/// An error when the model has connections and the part can't take them, as a save must neither
/// lose them silently nor drop the part's other connections, and when a connection read from the
/// part was removed while a table or query table still refers to it. `names` is as in [`part`].
fn merge(data: &[u8], wb: &Workbook, names: &HashMap<u32, String>) -> Result<Kept, IoError> {
    let fail = |why: &str| {
        if wb.web_connections.is_empty() {
            Ok(Kept::Unchanged)
        } else {
            Err(IoError::Format(format!("the workbook's data connections part {why}, so its web connections can't be saved")))
        }
    };
    let decoded = xml::to_utf8(data);
    let Ok(text) = std::str::from_utf8(&decoded) else { return fail("is not text") };
    let Some(mut found) = scan(text) else { return fail("does not parse") };
    cap(&mut found);
    let none = wb.web_connections.is_empty() && found.read == 0;
    if none && wb.web_connections_read.is_empty() {
        return Ok(Kept::Unchanged);
    }
    let unread = found.blocks.iter().filter(|b| b.saved.is_none()).filter_map(|b| b.id);
    let taken: HashSet<u32> = unread.chain(found.other_ids.iter().copied()).collect();
    let refs = table_refs(wb);
    let live: HashSet<u32> = taken.iter().copied().chain(wb.web_connections.iter().filter_map(|c| c.connection_id)).collect();
    // The ones read before the Data Model's writer made this part, which never held them, included.
    let read = found.blocks.iter().filter(|b| b.saved.is_some()).filter_map(|b| b.id).chain(wb.web_connections_read.iter().copied());
    removed_in_use(wb, read, &live)?;
    if none {
        return Ok(Kept::Unchanged);
    }
    if wb.web_connections.is_empty() && !found.other && found.others == 0 && found.blocks.iter().all(|b| b.saved.is_some()) {
        return Ok(Kept::Dropped);
    }
    let Some((end, end_stop)) = found.end else {
        // A self-closing root holds no connection to keep.
        return Ok(Kept::Merged(part(wb, names)));
    };
    // A removed connection's id too: a table or query table may still refer to it.
    let mut reserved: HashSet<u32> = found.blocks.iter().filter_map(|b| b.id).collect();
    reserved.extend(found.nested.iter().chain(&found.other_ids).copied());
    reserved.extend(refs);
    let Some(ids) = ids(&wb.web_connections, &taken, &reserved) else { return fail("has no connection id left") };
    let ours = connections(text, &found, wb, &ids, names)?;
    // The prolog is written anew: the text is UTF-8 now, whatever the original declaration says.
    let mut x = String::from(XML_DECL);
    let mut at = found.root;
    let mut written = false;
    for b in found.blocks.iter().filter(|b| b.saved.is_some()) {
        let Some(kept) = text.get(at..b.start) else { return fail("could not be read") };
        x.push_str(kept);
        if !written {
            // Where the first connection read was, so the model's come back in the same order.
            x.push_str(&ours);
            written = true;
        }
        at = b.stop;
    }
    let (Some(kept), Some(end_tag)) = (text.get(at..end), text.get(end..end_stop)) else { return fail("could not be read") };
    x.push_str(kept);
    if !written {
        x.push_str(&ours);
    }
    x.push_str(end_tag);
    Ok(Kept::Merged(x.into_bytes()))
}

/// The start tag `tag` of a GridCraft `webConnection` with its `table` attribute set to `table`,
/// or left out for none, and its other attributes as the file wrote them.
fn retarget(tag: &str, table: Option<&str>) -> Option<String> {
    let (e, empty) = match Reader::from_str(tag).read_event().ok()? {
        Event::Start(e) => (e, false),
        Event::Empty(e) => (e, true),
        _ => return None,
    };
    let name = e.name();
    let name: &str = name.as_ref();
    let mut out = format!("<{name}");
    for a in e.attributes().with_checks(false).flatten() {
        let key: &str = a.key.as_ref();
        if key != "table" {
            out.push_str(&as_written(&a));
        }
    }
    if let Some(name) = table {
        let _ = write!(out, " table=\"{}\"", esc_attr(name));
    }
    out.push_str(if empty { "/>" } else { ">" });
    Some(out)
}

/// The model's connections for a part the file had, under `ids`. One read from the part under the
/// same id and not changed since is written as the part held it, which keeps what this build does
/// not write, and so is one whose only change is the worksheet table it fills (renamed, or
/// removed), with that table's name set in its extension; one changed otherwise is written anew
/// with the other attributes its `<connection>` had, and the worksheet table it named while no
/// table is written under that name and the connection is bound to none, and an error when that would
/// lose anything else, such as another program's extension.
fn connections(text: &str, found: &Part, wb: &Workbook, ids: &[u32], names: &HashMap<u32, String>) -> Result<String, IoError> {
    let mut x = String::new();
    for (i, (c, &id)) in wb.web_connections.iter().zip(ids).enumerate() {
        let read = found.blocks.iter().find(|b| b.saved.is_some() && b.id == Some(id) && c.connection_id == Some(id));
        let mut carried = Cow::Borrowed(SAVE_DATA);
        let mut unresolved = None;
        if let Some(b) = read {
            carried = Cow::Owned(format!("{}{}", b.save_data.as_deref().unwrap_or(SAVE_DATA), b.carried));
            let named = b.saved.as_ref().and_then(|s| s.table.as_deref());
            // Kept only while no table is written under it, as a reopen would bind it to that one.
            unresolved = named.filter(|name| c.table_id.is_none() && !names.values().any(|w| w.eq_ignore_ascii_case(name)));
            let same = b.saved.as_ref().is_some_and(|s| WebConnection { table_id: None, ..c.clone() } == s.conn);
            let table = destination(c, names, unresolved);
            // Table names match ignoring ASCII case, as the reader binds them.
            let same_table = match (table, named) {
                (Some(t), Some(n)) => t.eq_ignore_ascii_case(n),
                (t, n) => t == n,
            };
            if let Some(kept) = text.get(b.start..b.stop).filter(|_| same && same_table) {
                x.push_str(kept);
                continue;
            }
            // Only the table it fills changed: the file's connection, its form and everything this
            // build does not write included, with the new name.
            let patched = b.gc.filter(|_| same).and_then(|(start, stop)| {
                let tag = retarget(text.get(start..stop)?, table)?;
                Some(format!("{}{tag}{}", text.get(b.start..start)?, text.get(stop..b.stop)?))
            });
            if let Some(patched) = patched {
                x.push_str(&patched);
                continue;
            }
            if b.extras {
                let n = i + 1;
                return Err(IoError::Format(format!(
                    "web connection number {n} was changed, and its entry in the file holds settings that GridCraft can't keep with the change; remove the connection and add it again to save it"
                )));
            }
        }
        connection_xml(&mut x, c, id, found.prefixed, &carried, destination(c, names, unresolved));
    }
    Ok(x)
}

#[cfg(test)]
mod tests {
    use super::{BytesStart, NS_MAIN, Namespaces, scan};

    #[test]
    fn a_connection_that_is_not_read_keeps_only_its_id() {
        // A small file can hold millions of these.
        let text =
            format!(r#"<connections xmlns="{NS_MAIN}">{}<connection id="7" name="Sales" type="1"/></connections>"#, "<connection/>".repeat(1000));
        let part = scan(&text).unwrap();
        assert!(part.blocks.is_empty());
        assert_eq!((part.others, part.other_ids), (1001, vec![7]));
    }

    #[test]
    fn a_namespace_prefix_is_held_only_while_it_matters() {
        let mut namespaces = Namespaces::default();
        let mut open = |xml: &str| {
            let prefixes = namespaces.open(&BytesStart::from_content(xml, 1));
            (prefixes, namespaces.get("a"), namespaces.0.len())
        };
        // One that is not looked for is not held.
        assert_eq!(open(r#"x xmlns:b="urn:1" xmlns="urn:2""#), (vec![], None, 0));
        assert_eq!(open(&format!(r#"x xmlns:a="{NS_MAIN}""#)), (vec!["a".to_string()], Some(NS_MAIN), 1));
        // Unless it hides one that is, until it ends.
        assert_eq!(open(r#"x xmlns:a="urn:1" xmlns:b="urn:1""#), (vec!["a".to_string()], None, 1));
        namespaces.close(&["a".to_string()]);
        assert_eq!(namespaces.get("a"), Some(NS_MAIN));
        namespaces.close(&["a".to_string()]);
        assert!(namespaces.0.is_empty());
    }
}
