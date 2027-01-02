//! GridCraft's Get & Transform queries in an XLSX package.
//!
//! Excel keeps its own Power Query definitions in a `DataMashup` custom XML part (a binary
//! package) with connections and query tables; GridCraft passes those through untouched. Its own
//! query definitions (typed steps, `gridcraft_model::query`) go in a separate custom XML part,
//! `customXml/gridcraftQueries.xml`, whose root element is in GridCraft's namespace and holds the
//! definitions as JSON text. Custom XML parts are kept by Excel when it saves, so a workbook keeps
//! its queries through a round trip; the loaded tables are ordinary tables Excel opens as such.

use std::sync::Arc;

use gridcraft_model::query::{MAX_QUERIES, QueryLoad};
use gridcraft_model::{Preserved, Query, TableColumn, Workbook};

use crate::IoError;
use crate::package::Rel;
use crate::read::Ctx;
use crate::write::{Out, Rels, XML_DECL};
use crate::xml::esc;

/// The namespace of GridCraft's query part.
pub const NS_QUERIES: &str = "urn:gridcraft:queries:1";
const ROOT: &str = "gridcraftQueries";
const PART: &str = "customXml/gridcraftQueries.xml";
const CT_PROPS: &str = "application/vnd.openxmlformats-officedocument.customXmlProperties+xml";
const REL_PROPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXmlProps";
/// The version of the definitions this reads and writes.
const VERSION: &str = "1";
/// The data store item id of the part but for its last two digits (fixed, so saves are
/// reproducible).
const ITEM_ID: &str = "3C1F8A52-7D4E-4B19-9F2A-6E0B5D8C1A";
/// Largest query part read.
const MAX_PART: u64 = 64 * 1024 * 1024;

/// Reads GridCraft's query part if the workbook has one; returns the queries and the part names
/// that belong to it (so pass-through doesn't keep a second copy).
pub fn read(cx: &mut Ctx<'_>, wb_rels: &[Rel]) -> (Vec<Query>, Vec<String>) {
    for r in wb_rels.iter().filter(|r| r.kind.eq_ignore_ascii_case("customXml") && !r.external) {
        let Ok(Some(bytes)) = cx.pkg.read_limited(&r.target, MAX_PART) else { continue };
        // A quick look before parsing: Excel's DataMashup and other custom XML are left alone.
        let head = String::from_utf8_lossy(bytes.get(..bytes.len().min(512)).unwrap_or(&[]));
        if !head.contains(ROOT) || !head.contains(NS_QUERIES) {
            continue;
        }
        let Ok(root) = crate::xml::parse(&bytes) else {
            cx.warn("this workbook's queries could not be read; they are kept as they are");
            continue;
        };
        if root.name != ROOT {
            continue;
        }
        let mut parts = vec![r.target.clone()];
        if let Ok(item_rels) = cx.pkg.rels(&r.target) {
            parts.extend(item_rels.into_iter().filter(|x| !x.external).map(|x| x.target));
        }
        let read = match root.attr("version") {
            None | Some(VERSION) => serde_json::from_str::<Vec<Query>>(root.text.trim()).map_err(|e| e.to_string()),
            Some(v) => Err(format!("they are of version {v}")),
        };
        match read.and_then(|q| if q.len() > MAX_QUERIES { Err(format!("there are more than {MAX_QUERIES}")) } else { Ok(q) }) {
            Ok(queries) => return (queries, parts),
            Err(e) => {
                // Definitions of a later version, or too many: the part stays with the kept
                // content, so saving here doesn't lose them.
                cx.warn(format!("this workbook's queries could not be read; they are kept as they are: {e}"));
            }
        }
    }
    (vec![], vec![])
}

/// Removes the query part (read into the model) from the workbook's kept content.
pub fn unkeep(preserved: &mut Option<Arc<Preserved>>, parts: &[String]) {
    if parts.is_empty() {
        return;
    }
    let Some(p) = preserved.as_mut() else { return };
    let p = Arc::make_mut(p);
    p.rels.retain(|r| r.external || !parts.iter().any(|x| x.eq_ignore_ascii_case(&r.target)));
    p.parts.retain(|x| !parts.iter().any(|n| n.eq_ignore_ascii_case(&x.name)));
    if p.is_empty() {
        *preserved = None;
    }
}

/// The columns of the table `load` wrote.
fn columns_of<'a>(wb: &'a mut Workbook, load: &QueryLoad) -> Option<&'a mut Vec<TableColumn>> {
    let (si, ti) = wb.table(load.table.as_deref()?)?;
    Some(&mut wb.sheet_mut(si)?.tables.get_mut(ti)?.columns)
}

/// Tells the columns each query loaded in its table, once the sheets are read: the file says which
/// by their headers.
pub fn bind(wb: &mut Workbook) {
    let mut queries = std::mem::take(&mut wb.queries);
    let in_tables = wb.sheets.iter().flat_map(|s| &s.tables).flat_map(|t| &t.columns).filter_map(|c| c.query_field_id);
    let mut free = gridcraft_model::query::free_fields(in_tables.chain(queries.iter().flat_map(|q| q.load.fields.iter().copied())).collect());
    for load in queries.iter_mut().map(|q| &mut q.load) {
        let mut shown = std::mem::take(&mut load.shown);
        if load.fields.len() != load.columns.len() || shown.len() != load.columns.len() {
            // Not said: the headers are the ones it loaded.
            load.fields = free.by_ref().take(load.columns.len()).collect();
            shown.clone_from(&load.columns);
        }
        let Some(columns) = columns_of(wb, load) else { continue };
        for (field, name) in load.fields.iter().zip(&shown).filter(|(_, name)| !name.is_empty()) {
            if let Some(c) = columns.iter_mut().find(|c| c.query_field_id.is_none() && c.name.to_lowercase() == name.to_lowercase()) {
                c.query_field_id = Some(*field);
            }
        }
    }
    wb.queries = queries;
}

/// The query part's XML.
fn body(wb: &Workbook) -> String {
    let mut queries = wb.queries.clone();
    for load in queries.iter_mut().map(|q| &mut q.load) {
        let columns = load
            .table
            .as_deref()
            .and_then(|t| wb.table(t))
            .and_then(|(si, ti)| wb.sheet(si)?.tables.get(ti))
            .map(|t| t.columns.as_slice())
            .unwrap_or_default();
        let header = |f: &u32| columns.iter().find(|c| c.query_field_id == Some(*f)).map(|c| c.name.clone()).unwrap_or_default();
        load.shown = load.fields.iter().map(header).collect();
    }
    // XML can't hold these two, and JSON doesn't need to escape them.
    let json = serde_json::to_string(&queries).unwrap_or_default().replace('\u{FFFE}', "\\ufffe").replace('\u{FFFF}', "\\uffff");
    format!("{XML_DECL}<{ROOT} xmlns=\"{NS_QUERIES}\" version=\"{VERSION}\">{}</{ROOT}>", esc(&json))
}

/// Refuses to save queries that couldn't be read back.
pub fn check(wb: &Workbook) -> Result<(), IoError> {
    if !wb.queries.is_empty() && body(wb).len() as u64 > MAX_PART {
        return Err(IoError::TooLarge(format!("its queries take more than {} MB", MAX_PART / (1024 * 1024))));
    }
    Ok(())
}

/// A data store item id that no kept part has.
fn item_id(wb: &Workbook) -> String {
    let kept = wb.preserved.iter().flat_map(|p| &p.parts).filter(|p| p.name.to_ascii_lowercase().starts_with("customxml/"));
    let kept: Vec<String> = kept.filter(|p| p.data.len() < 4096).map(|p| String::from_utf8_lossy(&p.data).to_ascii_uppercase()).collect();
    let mut ids = (0x47..=0xFF_u32).map(|n| format!("{{{ITEM_ID}{n:02X}}}"));
    ids.clone().find(|id| !kept.iter().any(|k| k.contains(id.as_str()))).or_else(|| ids.next_back()).unwrap_or_default()
}

/// Writes the query part when the workbook has queries.
pub fn write(wb: &Workbook, wb_rels: &mut Rels, out: &mut Out) {
    if wb.queries.is_empty() {
        return;
    }
    let x = body(wb);
    out.default_type("xml", "application/xml");
    // Free unless definitions that couldn't be read were kept under that name.
    let part = out.kept.claim(PART);
    let stem = part.trim_start_matches("customXml/").trim_end_matches(".xml").to_string();
    out.part(&part, None, x.into_bytes());
    let props = format!(
        "{XML_DECL}<ds:datastoreItem ds:itemID=\"{}\" xmlns:ds=\"http://schemas.openxmlformats.org/officeDocument/2006/customXml\"><ds:schemaRefs><ds:schemaRef ds:uri=\"{NS_QUERIES}\"/></ds:schemaRefs></ds:datastoreItem>",
        item_id(wb)
    );
    let props_part = out.kept.claim(&format!("customXml/{stem}Props.xml"));
    out.part(&props_part, Some(CT_PROPS), props.into_bytes());
    let mut item_rels = Rels::default();
    item_rels.add_uri(REL_PROPS, props_part.trim_start_matches("customXml/"));
    out.part(&format!("customXml/_rels/{stem}.xml.rels"), None, item_rels.xml().into_bytes());
    wb_rels.add("customXml", &format!("../{part}"));
}
