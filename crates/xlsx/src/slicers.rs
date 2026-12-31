//! Table slicers ([MS-XLSX]): the slicer cache parts of the workbook, the slicer parts of its sheets
//! and the drawing frames that place them.
//!
//! A table slicer names a cache; the cache names a table by the id in its table part and a column by
//! its `tableColumn` id. The filtering itself is the table's own `autoFilter`, which is read and
//! written with the table. Slicers of PivotTables are not modelled and are reported when dropped.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use gridcraft_model::{Anchor, Sheet, Slicer, Table, Workbook};

use crate::IoError;
use crate::package::Rel;
use crate::read::Ctx;
use crate::tables::EMU_PER_PX as EMU;
use crate::write::{CT_SLICER, CT_SLICER_CACHE, NS_MAIN, Out, REL_SLICER, REL_SLICER_CACHE, Rels, XML_DECL};
use crate::xml::{esc, esc_attr};

pub(crate) const EXT_WORKBOOK: &str = "{46BE6895-7355-4a93-B00E-2C351335B9C9}";
pub(crate) const EXT_SHEET: &str = "{3A4CF648-6AED-40f4-86FF-DC5316D8AED3}";
const EXT_CACHE: &str = "{2F2917AC-EB37-4324-AD4E-5DD8C200BD13}";
const NS_X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const NS_X15: &str = "http://schemas.microsoft.com/office/spreadsheetml/2010/11/main";
/// Slicers read from one workbook at most.
const MAX_SLICERS: usize = 10_000;

// ---------------------------------------------------------------- reading

struct CacheIn {
    table_id: u32,
    column_id: u32,
    descending: bool,
}

struct SlicerIn {
    sheet: usize,
    cache: String,
    caption: Option<String>,
    anchor: Option<Anchor>,
    style: String,
    columns: u32,
    show_header: bool,
    button_height: f32,
}

/// What has been read of the workbook's slicers, until every table is known.
#[derive(Default)]
pub(crate) struct SlicersIn {
    caches: HashMap<String, CacheIn>,
    /// Every cache name, table or not: each comes with a placeholder defined name.
    names: HashSet<String>,
    /// Table id in the file → (table name, `tableColumn` id → column name).
    tables: HashMap<u32, (String, HashMap<u32, String>)>,
    /// The current sheet's slicer frames by slicer name.
    pub(crate) frames: HashMap<String, Anchor>,
    found: Vec<SlicerIn>,
    skipped: usize,
}

impl SlicersIn {
    /// Records a table as its part names it.
    pub(crate) fn table(&mut self, file_id: u32, name: &str, columns: impl Iterator<Item = (u32, String)>) {
        self.tables.insert(file_id, (name.to_string(), columns.collect()));
    }

    /// Whether a defined name is one the writer makes again: the filter's range, or the
    /// placeholder Excel keeps for a slicer cache, which is always a name of the workbook.
    pub(crate) fn is_regenerated_name(&self, lower: &str, text: &str, sheet_scoped: bool) -> bool {
        lower == "_xlnm._filterdatabase" || (!sheet_scoped && text == "#N/A" && self.names.contains(lower))
    }
}

pub(crate) fn read_caches(cx: &mut Ctx<'_>, wb_rels: &[Rel]) -> Result<(), IoError> {
    for rel in wb_rels.iter().filter(|r| r.kind == "slicerCache" && !r.external).take(MAX_SLICERS) {
        let Some(x) = cx.optional_xml(&rel.target)? else { continue };
        let Some(name) = x.attr("name") else { continue };
        cx.slicers.names.insert(name.to_lowercase());
        let table = x.child("extLst").into_iter().flat_map(|l| l.kids("ext")).find_map(|e| e.child("tableSlicerCache")).and_then(|t| {
            Some(CacheIn {
                table_id: t.attr_u32("tableId")?,
                column_id: t.attr_u32("column")?,
                descending: t.attr("sortOrder") == Some("descending"),
            })
        });
        if let Some(cache) = table {
            cx.slicers.caches.insert(name.to_string(), cache);
        }
    }
    Ok(())
}

/// Reads the slicer parts of the sheet that will be model sheet `sheet`, after its drawing.
pub(crate) fn read_sheet(cx: &mut Ctx<'_>, rels: &[Rel], sheet: usize) -> Result<(), IoError> {
    let frames = std::mem::take(&mut cx.slicers.frames);
    for rel in rels.iter().filter(|r| r.kind == "slicer" && !r.external) {
        let Some(x) = cx.optional_xml(&rel.target)? else {
            cx.warn(format!("missing slicer part {}", rel.target));
            continue;
        };
        for e in x.kids("slicer") {
            if cx.slicers.found.len() >= MAX_SLICERS {
                cx.slicers.skipped += 1;
                continue;
            }
            let Some(cache) = e.attr("cache") else { continue };
            let button_height = e
                .attr_f64("rowHeight")
                .map(|v| (v / EMU) as f32)
                .filter(|v| v.is_finite() && *v > 0.0)
                .map_or(Slicer::BUTTON_HEIGHT, |v| v.clamp(12.0, 200.0));
            cx.slicers.found.push(SlicerIn {
                sheet,
                cache: cache.to_string(),
                caption: e.attr("caption").map(str::to_string),
                anchor: e.attr("name").and_then(|n| frames.get(n).copied()),
                style: e.attr("style").unwrap_or("").to_string(),
                columns: e.attr_u32("columnCount").unwrap_or(1).clamp(1, 20),
                show_header: e.flag("showCaption", true),
                button_height,
            });
        }
    }
    Ok(())
}

/// Adds the slicers read to their sheets, once every table has been read.
pub(crate) fn finish(cx: &mut Ctx<'_>, wb: &mut Workbook) {
    let found = std::mem::take(&mut cx.slicers.found);
    let mut skipped = cx.slicers.skipped;
    for s in found {
        let target = cx.slicers.caches.get(&s.cache).and_then(|c| {
            let (table, columns) = cx.slicers.tables.get(&c.table_id)?;
            Some((table.clone(), columns.get(&c.column_id)?.clone(), c.descending))
        });
        let Some((table, column, descending)) = target else {
            skipped += 1;
            continue;
        };
        // The selection is what the table's filter holds for the column.
        let selected = wb.sheets.iter().flat_map(|sh| &sh.tables).find(|t| t.name == table).and_then(|t| {
            let off = t.column_index(&column)? as u32;
            match t.filter.iter().find(|(o, _)| *o == off) {
                Some((_, gridcraft_model::FilterCriterion::Values { values, .. })) => Some(values.clone()),
                _ => None,
            }
        });
        let id = cx.next_object_id();
        let Some(sheet) = wb.sheet_mut(s.sheet) else { continue };
        // A slicer with no drawing frame still gets a place: beside the sheet's first cells.
        let anchor = s.anchor.unwrap_or(Anchor { width: 168.0, height: 200.0, ..Anchor::default() });
        let mut slicer = Slicer::new(id, table, column, anchor);
        slicer.caption = s.caption.unwrap_or_else(|| slicer.column.clone());
        slicer.style = s.style;
        slicer.columns = s.columns;
        slicer.show_header = s.show_header;
        slicer.button_height = s.button_height;
        slicer.descending = descending;
        slicer.selected = selected;
        sheet.slicers.push(slicer);
    }
    if skipped > 0 {
        cx.warn(format!("{skipped} slicer(s) that are not connected to a table (PivotTable slicers are not supported) were dropped"));
    }
}

// ---------------------------------------------------------------- writing

struct CacheOut {
    name: String,
    table: String,
    column: String,
    column_id: usize,
    descending: bool,
}

/// What has been written of the workbook's slicers so far.
#[derive(Default)]
pub struct SlicersOut {
    /// Lower-cased table name → the id its table part was written with.
    table_ids: HashMap<String, u32>,
    caches: Vec<CacheOut>,
    names: HashSet<String>,
    parts: u32,
}

impl SlicersOut {
    pub(crate) fn table(&mut self, name: &str, id: u32) {
        self.table_ids.insert(name.to_lowercase(), id);
    }
}

/// A slicer about to be written, with the names that tie its parts together.
pub(crate) struct Planned<'a> {
    pub(crate) slicer: &'a Slicer,
    pub(crate) name: String,
    cache: String,
}

fn unique(used: &mut HashSet<String>, base: &str, separator: &str) -> String {
    let mut name = base.to_string();
    let mut n = 1usize;
    while !used.insert(name.to_lowercase()) {
        name = format!("{base}{separator}{n}");
        n += 1;
    }
    name
}

/// Names the slicers of `sheet`. A slicer whose table or column is gone is left out: it would
/// point at nothing, which Excel reports as damage.
pub(crate) fn plan<'a>(wb: &Workbook, sheet: &'a Sheet, out: &mut Out) -> Vec<Planned<'a>> {
    let mut planned = Vec::new();
    for slicer in &sheet.slicers {
        let table: Option<&Table> = wb.sheets.iter().flat_map(|s| &s.tables).find(|t| t.name.eq_ignore_ascii_case(&slicer.table));
        let Some((table, index)) = table.and_then(|t| Some((t, t.column_index(&slicer.column)?))) else { continue };
        let column_id = index + 1;
        // The sort order is the cache's, so slicers that sort differently need one each.
        let existing = out
            .slicers
            .caches
            .iter()
            .find(|c| c.table.eq_ignore_ascii_case(&table.name) && c.column_id == column_id && c.descending == slicer.descending);
        let cache = match existing {
            Some(c) => c.name.clone(),
            None => {
                let safe: String = slicer.column.chars().take(200).map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
                let mut used: HashSet<String> = wb.names.iter().map(|n| n.name.to_lowercase()).collect();
                used.extend(out.slicers.caches.iter().map(|c| c.name.to_lowercase()));
                let name = unique(&mut used, &format!("Slicer_{safe}"), "_");
                out.slicers.caches.push(CacheOut {
                    name: name.clone(),
                    table: table.name.clone(),
                    column: slicer.column.clone(),
                    column_id,
                    descending: slicer.descending,
                });
                name
            }
        };
        let name = unique(&mut out.slicers.names, &slicer.column, " ");
        planned.push(Planned { slicer, name, cache });
    }
    planned
}

/// Writes the sheet's slicer part and returns the sheet extension that lists it.
pub(crate) fn write_sheet(planned: &[Planned<'_>], rels: &mut Rels, out: &mut Out) -> String {
    if planned.is_empty() {
        return String::new();
    }
    out.slicers.parts += 1;
    let n = out.slicers.parts;
    let mut xml = format!("{XML_DECL}<slicers xmlns=\"{NS_X14}\" xmlns:x=\"{NS_MAIN}\">");
    for p in planned {
        let s = p.slicer;
        let _ = write!(xml, "<slicer name=\"{}\" cache=\"{}\" caption=\"{}\"", esc_attr(&p.name), esc_attr(&p.cache), esc_attr(&s.caption));
        if s.columns > 1 {
            let _ = write!(xml, " columnCount=\"{}\"", s.columns);
        }
        if !s.show_header {
            xml.push_str(" showCaption=\"0\"");
        }
        if !s.style.is_empty() {
            let _ = write!(xml, " style=\"{}\"", esc_attr(&s.style));
        }
        let _ = write!(xml, " rowHeight=\"{}\"/>", (f64::from(s.button_height) * EMU).round() as i64);
    }
    xml.push_str("</slicers>");
    out.part(&format!("xl/slicers/slicer{n}.xml"), Some(CT_SLICER), xml.into_bytes());
    let rid = rels.add_uri(REL_SLICER, &format!("../slicers/slicer{n}.xml"));
    format!(
        "<ext uri=\"{EXT_SHEET}\" xmlns:x15=\"{NS_X15}\"><x14:slicerList xmlns:x14=\"{NS_X14}\"><x14:slicer r:id=\"{rid}\"/></x14:slicerList></ext>"
    )
}

/// Writes the cache parts once every table has its id; returns the workbook extension and the
/// placeholder defined names that go with them.
pub(crate) fn finish_write(out: &mut Out, wb_rels: &mut Rels) -> (String, String) {
    let caches = std::mem::take(&mut out.slicers.caches);
    let (mut entries, mut names) = (String::new(), String::new());
    let mut n = 0;
    for c in &caches {
        let Some(&table_id) = out.slicers.table_ids.get(&c.table.to_lowercase()) else { continue };
        n += 1;
        let sort = if c.descending { " sortOrder=\"descending\"" } else { "" };
        let xml = format!(
            "{XML_DECL}<slicerCacheDefinition xmlns=\"{NS_X14}\" xmlns:x=\"{NS_MAIN}\" xmlns:x15=\"{NS_X15}\" name=\"{}\" sourceName=\"{}\"><extLst><x:ext uri=\"{EXT_CACHE}\" xmlns:x15=\"{NS_X15}\"><x15:tableSlicerCache tableId=\"{table_id}\" column=\"{}\"{sort}/></x:ext></extLst></slicerCacheDefinition>",
            esc_attr(&c.name),
            esc_attr(&c.column),
            c.column_id
        );
        out.part(&format!("xl/slicerCaches/slicerCache{n}.xml"), Some(CT_SLICER_CACHE), xml.into_bytes());
        let rid = wb_rels.add_uri(REL_SLICER_CACHE, &format!("slicerCaches/slicerCache{n}.xml"));
        let _ = write!(entries, "<x14:slicerCache r:id=\"{rid}\"/>");
        let _ = write!(names, "<definedName name=\"{}\">{}</definedName>", esc_attr(&c.name), esc("#N/A"));
    }
    if entries.is_empty() {
        return Default::default();
    }
    let ext =
        format!("<ext uri=\"{EXT_WORKBOOK}\" xmlns:x15=\"{NS_X15}\"><x15:slicerCaches xmlns:x14=\"{NS_X14}\">{entries}</x15:slicerCaches></ext>");
    (ext, names)
}

/// The drawing object of a table slicer: the frame, and what an application without slicers shows.
pub(crate) fn frame_xml(name: &str, id: usize, xfrm: &str, fallback_xfrm: &str) -> String {
    let name = esc_attr(name);
    format!(
        "<mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"><mc:Choice xmlns:sle15=\"http://schemas.microsoft.com/office/drawing/2012/slicer\" Requires=\"sle15\"><xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{id}\" name=\"{name}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>{xfrm}<a:graphic><a:graphicData uri=\"http://schemas.microsoft.com/office/drawing/2010/slicer\"><sle:slicer xmlns:sle=\"http://schemas.microsoft.com/office/drawing/2010/slicer\" name=\"{name}\"/></a:graphicData></a:graphic></xdr:graphicFrame></mc:Choice><mc:Fallback><xdr:sp macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"0\" name=\"\"/><xdr:cNvSpPr><a:spLocks noTextEdit=\"1\"/></xdr:cNvSpPr></xdr:nvSpPr><xdr:spPr>{fallback_xfrm}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></xdr:spPr><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>A table slicer, which this application cannot show.</a:t></a:r></a:p></xdr:txBody></xdr:sp></mc:Fallback></mc:AlternateContent>"
    )
}
