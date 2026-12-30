//! Printing: Page Setup, pagination and PDF output (File › Print, File › Export › PDF).
//!
//! Sheets are paginated like Excel: the print area (or the used range plus drawing objects) is
//! split into bands of rows and columns that fit the printable area at the page scale, honouring
//! manual breaks, repeated title rows/columns, headings, Fit To and centring, and the pages follow
//! the sheet's page order ("down, then over" by default, or "over, then down"). Each page is
//! drawn into a PDF with `gridcraft-pdf`: fills, gridlines, borders, formatted text (fonts mapped
//! to the standard 14 PDF fonts), merged cells, wrapping, overflow into empty neighbours,
//! conditional formats, table styles, charts, images, shapes and sparklines. Headers and footers
//! support `&L`/`&C`/`&R` sections and the `&P &N &D &T &A &F &Z` codes. A page range
//! (`from`/`to`, File › Print's Pages … to …) prints some of the job's pages, each still numbered
//! as in the whole job.

use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, RangeRef, Value};
#[cfg(test)]
use gridcraft_model::{Alignment, CellPicture, Image, SheetViewMode};
use gridcraft_model::{
    Anchor, BorderLine, BorderStyle, Borders, Color, HAlign, Orientation, PageOrder, PatternType, PrintSettings, ReadingOrder, ShapeKind, Sheet,
    Style, StyleId, StyleTable, Underline, VAlign, Visibility, Workbook,
};
use gridcraft_pdf::{Baseline, Font, Page, PdfDoc, Point, Rect, Rgb, TextDirection};
use serde_json::{Value as Json, json};

use super::{
    CommandSpec, EngineError, Result, Session, bad, bool_param, cmd, edit, f64_param, has_doc, split_sheet, str_param, target_sheet, u32_param,
};

mod draw;
mod header_footer;
mod layout;
mod objects;
mod text;

use draw::{Block, PrintedBlock, draw_block, draw_block_links, draw_headings, make_block, printed_target};
use header_footer::draw_header_footer;
pub use header_footer::{
    HF_FIELDS, HfContext, HfSection, codes_to_fields, expand_header_footer, fields_to_codes, hf_date_time, join_header_footer, split_header_footer,
};

/// What a chart's drawing costs in the PDF: one unit per primitive plus one per path point (a
/// smoothed line holds thousands of points, each written out) and per point of a wedge's outline.
fn chart_cost(prims: &[gridcraft_chart::Prim]) -> usize {
    use gridcraft_chart::Prim;
    prims
        .iter()
        .map(|p| match p {
            Prim::Line { pts, .. } | Prim::Polygon { pts, .. } => pts.len().saturating_add(1),
            // At most 400 steps along each of the outer and inner arcs (see `draw_prims`).
            Prim::Wedge { .. } => 803,
            _ => 1,
        })
        .fold(0, usize::saturating_add)
}

/// Most chart cost units (primitives and path points, see [`chart_cost`]) one render draws across all pages.
const MAX_CHART_PRIMS: usize = 4_000_000;

#[cfg(test)]
use layout::bands;
pub(crate) use layout::split_bands;
pub use layout::{PrintOptions, SheetLayout, layout_sheet, layouts, page_break_bands, paper_size, print_range};
use layout::{seg_size, segments};
use objects::{PicCache, draw_objects};
pub use text::cell_print_text_override;
#[cfg(test)]
use text::{center_across_width, wrap_lines};

pub(super) struct PaperCommandParams {
    pub(super) size: String,
    setup: String,
}

pub(super) static PAPER_COMMAND_PARAMS: std::sync::LazyLock<PaperCommandParams> = std::sync::LazyLock::new(|| {
    let papers = gridcraft_model::paper::PAPERS.map(|(name, _, _)| name).join("|");
    PaperCommandParams {
        size: format!("{{paper: {papers} (B4/B5/B6 are the JIS sizes)}}"),
        setup: format!(
            "{{sheet?, orientation?: portrait|landscape, paper?: {papers} (B4/B5/B6 are the JIS sizes), margins?: {{left,right,top,bottom,header,footer}} (inches; also accepted as top-level keys), scale?: 10..400, fitWidth?, fitHeight? (pages; 0 = automatic), fitToPage?: bool, centerH?, centerV?, gridlines?, headings?, draft?: bool (omit worksheet graphics and gridlines), header?: \"&L&A&RPage &P of &N\", footer?, printArea?: \"A1:F50\" (\"\" clears), titleRows?: \"1:2\", titleCols?: \"A:A\", rowBreaks?: [46, 91], colBreaks?: [\"K\"], pageOrder?: downThenOver|overThenDown, excluded?: bool (left out when the whole workbook prints, unless every visible sheet is)}} → the sheet's print settings"
        ),
    }
});

/// Registers print commands and the undoable Page Break Preview boundary move.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "pageLayout.movePageBreak",
            "Move Page Break",
            ["Page Layout", "Page Setup"],
            None,
            "{sheet?, axis: row|column, from, to} — move a visible internal break before the given 1-based row/column. Reduces print scale when needed; moving outside the print area removes a manual break.",
            has_doc,
            move_page_break
        ),
        cmd!(
            noundo "file.exportPdf",
            "Export as PDF",
            ["File", "Export"],
            None,
            "{path?, sheets?: active|all, range?: \"A1:F40\" or several areas \"A1:B5,D1:E5\", one run of pages each (active sheet), fitToPage?: bool, from?: page (1-based, counted over the whole job in sheet order), to?: page} → {pages, bytes, path} or {pages, bytes, base64} when no path. Honours each sheet's Page Setup. A page range prints only its pages, and their headers and footers keep the whole job's &P and &N; `from` after the last page is an error, `to` past it stops at the last page, and `from` greater than `to` prints the pages between them.",
            has_doc,
            export_pdf
        ),
        cmd!(
            noundo "file.print",
            "Print…",
            ["File"],
            Some("Cmd+P"),
            "{path?, sheets?: active|all, range?, fitToPage?: bool, from?: page (1-based, over the whole job), to?: page} → {pages, bytes, base64} — the PDF the UI hands to the system print dialog; a page range works as in file.exportPdf",
            has_doc,
            print
        ),
        cmd!(
            query "file.printPreview",
            "Print Preview",
            ["File"],
            None,
            "{page? (1-based), sheets?: active|all, range?, fitToPage?, from?: page, to?: page} → {pages, total, pageList: [{page, sheet, range, rows, columns, scale, paper, orientation, pageOrder, width, height}]} in print order; with a page range, pageList holds only the pages that print, under their numbers in the whole job of `total` pages",
            has_doc,
            print_preview
        ),
        CommandSpec {
            params: PAPER_COMMAND_PARAMS.setup.as_str(),
            ..cmd!("pageLayout.pageSetup", "Page Setup…", ["Page Layout", "Page Setup"], None, "", has_doc, page_setup)
        },
    ]
}

/// Sheet geometry is in pixels at 96 dpi; PDF units are points.
pub(crate) const PX_TO_PT: f32 = 0.75;
/// Most pages one export produces.
pub const MAX_PAGES: usize = 2000;

/// A rendered PDF, and whether some of its Arabic, Devanagari or Gujarati text was set without a
/// face for its script.
pub struct RenderedPdf {
    pub bytes: Vec<u8>,
    pub pages: usize,
    pub missing_arabic_font: bool,
    pub missing_indic_font: bool,
}

// No usable face was found, or the face found lacks a character or a readable outline.
const MISSING_ARABIC_FONT: &str = "Some Arabic text in this PDF shows as missing characters because no available font could draw it.";
const MISSING_INDIC_FONT: &str = "Some Devanagari or Gujarati text in this PDF shows as missing characters because no available font could draw it.";
const MISSING_SCRIPT_FONTS: &str =
    "Some Arabic, Devanagari or Gujarati text in this PDF shows as missing characters because no available font could draw it.";

/// The warning for text a PDF could not draw, if any. One message, because the window shows one.
fn missing_font_warning(pdf: &RenderedPdf) -> Option<&'static str> {
    match (pdf.missing_arabic_font, pdf.missing_indic_font) {
        (true, true) => Some(MISSING_SCRIPT_FONTS),
        (true, false) => Some(MISSING_ARABIC_FONT),
        (false, true) => Some(MISSING_INDIC_FONT),
        (false, false) => None,
    }
}

/// Renders laid-out sheets to a PDF.
pub fn render_pdf(wb: &Workbook, layouts: &[SheetLayout], file: &str, path: &str) -> Result<RenderedPdf> {
    render_pdf_with_image_budget(wb, layouts, file, path, gridcraft_pdf::MAX_DOC_IMAGE_BYTES, 1..=usize::MAX)
}

/// [`render_pdf`] keeping at most `image_bytes` of picture data in the document (tests lower it
/// to exercise the cap without building gigabytes of pictures), for the pages numbered `pages`
/// (1-based, over the whole job). Pages outside it are skipped, and `&P` and `&N` keep the
/// numbers of the whole job.
fn render_pdf_with_image_budget(
    wb: &Workbook,
    layouts: &[SheetLayout],
    file: &str,
    path: &str,
    image_bytes: u64,
    pages: std::ops::RangeInclusive<usize>,
) -> Result<RenderedPdf> {
    let mut doc = PdfDoc::new();
    doc.set_image_budget(image_bytes);
    doc.info.title = if wb.props.title.is_empty() { file.to_string() } else { wb.props.title.clone() };
    doc.info.author = wb.props.author.clone();
    let total: usize = layouts.iter().map(|l| l.pages.len()).sum();
    let (date, time) = hf_date_time(wb);
    let mut page_no = 0usize;
    let mut pending_links = Vec::new();
    let mut printed_blocks = Vec::new();
    // Decoded pictures are reused across the pages their anchor covers: a floating picture
    // spanning 40 pages was decoded 40 times (#2389). Each page still keeps its own copy in the
    // PDF, within the document's image budget.
    let mut pics = PicCache::default();
    for lay in layouts {
        let Some(sh) = wb.sheet(lay.sheet) else { continue };
        let mut cf = crate::cf::CfCache::new();
        let k = lay.k();
        // Draft leaves the gridlines out of the print; the sheet's own option stays as it is.
        let gridlines = lay.settings.gridlines && !lay.settings.draft;
        let (aw, ah) = lay.avail();
        for (pi, (ri, ci)) in lay.pages.iter().enumerate() {
            page_no += 1;
            if !pages.contains(&page_no) {
                continue;
            }
            let (Some(rband), Some(cband)) = (lay.row_bands.get(*ri).copied(), lay.col_bands.get(*ci).copied()) else { continue };
            let rsegs = segments(lay.title_rows, rband);
            let csegs = segments(lay.title_cols, cband);
            let content_w = (lay.heading_w + csegs.iter().map(|s| seg_size(sh, *s, false)).sum::<f32>()) * k;
            let content_h = (lay.heading_h + rsegs.iter().map(|s| seg_size(sh, *s, true)).sum::<f32>()) * k;
            let ox = lay.margins[0] + if lay.settings.center_h { ((aw - content_w) / 2.0).max(0.0) } else { 0.0 };
            let oy = lay.margins[2] + if lay.settings.center_v { ((ah - content_h) / 2.0).max(0.0) } else { 0.0 };
            let page_index = doc.page_count();
            let pg = doc.add_page(lay.page_w, lay.page_h);
            let mut y = oy + lay.heading_h * k;
            let mut body: Option<Block> = None;
            for (rsi, rs) in rsegs.iter().enumerate() {
                let mut x = ox + lay.heading_w * k;
                for (csi, cs) in csegs.iter().enumerate() {
                    let b = make_block(wb, lay.sheet, sh, *rs, *cs, (x, y), lay);
                    draw_block(pg, &b, gridlines, &mut cf, &mut pics);
                    draw_block_links(pg, &b, page_index, &mut pending_links);
                    printed_blocks.push(PrintedBlock {
                        page: page_index,
                        sheet: lay.sheet,
                        rows: *rs,
                        cols: *cs,
                        x,
                        y,
                        k,
                        mirror_axis: sh.right_to_left.then_some(b.mirror_axis),
                    });
                    if lay.settings.headings {
                        draw_headings(pg, &b, rsi == 0, csi == 0, (ox, oy), (lay.heading_w * k, lay.heading_h * k));
                    }
                    x += seg_size(sh, *cs, false) * k;
                    if rsi + 1 == rsegs.len() && csi + 1 == csegs.len() {
                        body = Some(b);
                    }
                }
                y += seg_size(sh, *rs, true) * k;
            }
            if !lay.settings.draft
                && let Some(b) = &body
            {
                draw_objects(pg, wb, lay.sheet, sh, b, &mut pics);
            }
            if lay.settings.headings {
                let fill = [0xF2, 0xF2, 0xF2];
                let ox = if sh.right_to_left { lay.page_w - ox - lay.heading_w * k } else { ox };
                pg.fill_rect(ox, oy, lay.heading_w * k, lay.heading_h * k, fill);
                pg.rect_stroke(ox, oy, lay.heading_w * k, lay.heading_h * k, 0.3, [0xA0, 0xA0, 0xA0]);
            }
            let cx = HfContext {
                page: page_no,
                pages: total,
                sheet: sh.name.clone(),
                file: file.to_string(),
                path: path.to_string(),
                date: date.clone(),
                time: time.clone(),
            };
            draw_header_footer(pg, lay, lay.settings.hf_page(pi == 0, page_no), &cx);
        }
    }
    for link in pending_links {
        if let Some((target_page, x, y)) = printed_target(wb, &printed_blocks, link.sheet, &link.target)
            && let Some(page) = doc.page_mut(link.page)
        {
            let (lx, ly, w, h) = link.rect;
            page.link_page(Rect::new(lx, ly, w, h), target_page, Point::new(x, y));
        }
    }
    let pages = doc.page_count();
    let missing_arabic_font = doc.missing_arabic_font();
    let missing_indic_font = doc.missing_indic_font();
    let bytes = doc.finish().map_err(|error| EngineError::Other(error.to_string()))?;
    Ok(RenderedPdf { bytes, pages, missing_arabic_font, missing_indic_font })
}

// ---------------------------------------------------------------- commands

/// The PDF's bytes and page count, and the warning (also shown in the window) for text it could
/// not draw, which headless callers get in the command's result.
fn build_pdf(s: &mut Session, p: &Json, cmd: &str) -> Result<(Vec<u8>, usize, Option<&'static str>)> {
    let opts = PrintOptions::from_params(p, cmd)?;
    let d = s.doc()?;
    let lays = layouts(&d.wb, &opts);
    let (first, last) = opts.page_span(lays.iter().map(|l| l.pages.len()).sum(), cmd)?;
    let path = d.path.clone().unwrap_or_default();
    let pdf = render_pdf_with_image_budget(&d.wb, &lays, &d.display_title(), &path, gridcraft_pdf::MAX_DOC_IMAGE_BYTES, first..=last)?;
    let warning = missing_font_warning(&pdf);
    if let Some(warning) = warning {
        s.ui_requests.push(crate::UiRequest::Message(warning.into()));
    }
    Ok((pdf.bytes, pdf.pages, warning))
}

pub(crate) fn export_pdf(s: &mut Session, p: &Json) -> Result<Json> {
    let (bytes, pages, warning) = build_pdf(s, p, "file.exportPdf")?;
    let mut out = match str_param(p, "path").filter(|x| !x.is_empty()) {
        Some(path) => {
            crate::io::write_file(path, &bytes)?;
            json!({"pages": pages, "bytes": bytes.len(), "path": path})
        }
        None => json!({"pages": pages, "bytes": bytes.len(), "base64": crate::io::base64_encode(&bytes)}),
    };
    if let Some(warning) = warning {
        out["warning"] = json!(warning);
    }
    Ok(out)
}

fn print(s: &mut Session, p: &Json) -> Result<Json> {
    let (bytes, pages, warning) = build_pdf(s, p, "file.print")?;
    let mut out = json!({"pages": pages, "bytes": bytes.len(), "base64": crate::io::base64_encode(&bytes)});
    if let Some(warning) = warning {
        out["warning"] = json!(warning);
    }
    if let Some(path) = str_param(p, "path").filter(|x| !x.is_empty()) {
        crate::io::write_file(path, &bytes)?;
        out["path"] = json!(path);
    }
    Ok(out)
}

/// The pages a print would print, each with its number in the whole job: a page range lists only
/// the pages in it, under their own numbers.
fn print_preview(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "file.printPreview";
    let opts = PrintOptions::from_params(p, CMD)?;
    let d = s.doc()?;
    let lays = layouts(&d.wb, &opts);
    let total: usize = lays.iter().map(|l| l.pages.len()).sum();
    let (first, last) = opts.page_span(total, CMD)?;
    let mut list = Vec::new();
    let mut n = 0usize;
    for lay in &lays {
        let name = d.wb.sheet(lay.sheet).map(|s| s.name.clone()).unwrap_or_default();
        for (ri, ci) in &lay.pages {
            n += 1;
            if !(first..=last).contains(&n) {
                continue;
            }
            let (Some(rb), Some(cb)) = (lay.row_bands.get(*ri), lay.col_bands.get(*ci)) else { continue };
            let r = RangeRef::new(CellRef::new(rb.0, cb.0), CellRef::new(rb.1, cb.1));
            list.push(json!({
                "page": n,
                "sheet": name,
                "range": r.a1(),
                "rows": format!("{}:{}", rb.0 + 1, rb.1 + 1),
                "columns": format!("{}:{}", gridcraft_core::col_to_letters(cb.0), gridcraft_core::col_to_letters(cb.1)),
                "scale": (lay.scale * 1000.0).round() / 10.0,
                "paper": lay.settings.paper,
                "orientation": if lay.settings.orientation == Orientation::Landscape { "landscape" } else { "portrait" },
                "pageOrder": lay.settings.page_order.id(),
                "width": lay.page_w,
                "height": lay.page_h,
            }));
        }
    }
    if let Some(page) = u32_param(p, "page") {
        let page = (page as usize).max(1);
        if page > total {
            return Err(bad(CMD, format!("there are only {total} pages")));
        }
        let one = list
            .iter()
            .find(|pg| pg["page"].as_u64() == Some(page as u64))
            .cloned()
            .ok_or_else(|| bad(CMD, format!("page {page} is outside the pages to print ({first} to {last})")))?;
        return Ok(json!({"pages": list.len(), "total": total, "page": one}));
    }
    Ok(json!({"pages": list.len(), "total": total, "pageList": list}))
}

/// Moves a visible page boundary in one undoable edit, preserving unrelated active breaks and settings.
/// An outward move lowers the scale enough to keep the preceding band on one page, including
/// repeated titles and headings. Destinations requiring less than 10% are rejected atomically.
/// Fitted layouts discard inactive stored breaks on both axes when switching to a fixed scale.
fn move_page_break(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "pageLayout.movePageBreak";
    let si = target_sheet(s, p)?;
    let rows = match str_param(p, "axis") {
        Some("row") => true,
        Some("column") => false,
        _ => return Err(bad(CMD, "axis must be row or column")),
    };
    let limit = if rows { MAX_ROWS } else { MAX_COLS };
    let line = |key: &str| -> Result<u32> {
        p.get(key)
            .and_then(Json::as_u64)
            .filter(|v| (1..=u64::from(limit) + 1).contains(v))
            .map(|v| (v - 1) as u32)
            .ok_or_else(|| bad(CMD, format!("{key} must be a 1-based sheet boundary")))
    };
    let (from, to) = (line("from")?, line("to")?);
    let wb = &s.doc()?.wb;
    let sh = wb.sheet(si).ok_or_else(|| bad(CMD, "no such sheet"))?;
    let lay = layout_sheet(wb, si, &PrintOptions::default(), None).ok_or_else(|| bad(CMD, "no print layout"))?;
    let bands = if rows { &lay.row_bands } else { &lay.col_bands };
    let start = bands
        .iter()
        .find(|(_, end)| end.saturating_add(1) == from)
        .map(|(start, _)| *start)
        .ok_or_else(|| bad(CMD, "from must be a visible internal break"))?;
    let (lo, hi) = if rows { (lay.area.start.row, lay.area.end.row) } else { (lay.area.start.col, lay.area.end.col) };
    if from > hi {
        return Err(bad(CMD, "the outer border changes the print area"));
    }
    if from == to {
        return Ok(json!(sh.print));
    }
    // Fitted pagination ignores stored breaks; keep the result consistent with the visible preview.
    let mut breaks = if !lay.manual_breaks {
        vec![]
    } else if rows {
        sh.print.row_breaks.clone()
    } else {
        sh.print.col_breaks.clone()
    };
    let manual = lay.manual_breaks && breaks.contains(&from);
    breaks.retain(|b| *b != from);
    let inside = to > lo && to <= hi;
    if !inside && !manual {
        return Err(bad(CMD, "only a manual break can be removed outside the print area"));
    }
    let mut params = json!({"sheet": si});
    if inside {
        breaks.push(to);
        breaks.sort_unstable();
        breaks.dedup();
        if breaks.len() > 1026 {
            return Err(bad(CMD, "too many manual page breaks"));
        }
        // A surviving manual break crossed by the gesture starts the preceding page.
        let start = breaks.iter().copied().filter(|b| *b > start && *b < to).max().unwrap_or(start);
        // Prefix offsets avoid iterating over a possibly whole-sheet destination.
        let offset = |i| if rows { sh.row_top(i) } else { sh.col_left(i) };
        let titles = if rows { lay.title_rows } else { lay.title_cols };
        let repeat = titles.filter(|(a, _)| *a < start).map_or(0.0, |(a, b)| offset((b + 1).min(start)) - offset(a));
        let heading = if rows { lay.heading_h } else { lay.heading_w };
        let size = offset(to) - offset(start) + repeat + f64::from(heading);
        let (aw, ah) = lay.avail();
        let room = if rows { ah } else { aw };
        let fit = (f64::from(room) / (size.max(1.0) * f64::from(PX_TO_PT)) * 100.0).floor();
        if fit < 10.0 {
            return Err(bad(CMD, "destination cannot fit at the minimum print scale (10%)"));
        }
        let scale =
            if lay.manual_breaks { u32::from(lay.settings.scale.clamp(10, 400)) } else { (lay.scale * 100.0).floor().clamp(10.0, 400.0) as u32 };
        params["scale"] = json!(scale.min(fit.min(400.0) as u32));
        if !lay.manual_breaks {
            params[if rows { "colBreaks" } else { "rowBreaks" }] = json!([]);
        }
    }
    params[if rows { "rowBreaks" } else { "colBreaks" }] = json!(breaks.iter().map(|b| b + 1).collect::<Vec<_>>());
    page_setup(s, &params)
}

/// Validates and applies only the supplied print settings as one undoable sheet edit.
fn page_setup(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "pageLayout.pageSetup";
    let si = target_sheet(s, p)?;
    let orientation = match str_param(p, "orientation") {
        None => None,
        Some("portrait") => Some(Orientation::Portrait),
        Some("landscape") => Some(Orientation::Landscape),
        Some(o) => return Err(bad(CMD, format!("orientation must be portrait or landscape, not `{o}`"))),
    };
    let page_order = match p.get("pageOrder") {
        None => None,
        Some(v) => match v.as_str().and_then(PageOrder::parse) {
            Some(o) => Some(o),
            None => {
                let shown = v.as_str().map_or_else(|| v.to_string(), str::to_string);
                return Err(bad(CMD, format!("pageOrder must be downThenOver or overThenDown, not `{shown}`")));
            }
        },
    };
    let paper = match str_param(p, "paper") {
        None => None,
        Some(name) => {
            // Stored under its table name, which every file format knows.
            let paper = gridcraft_model::paper::canonical(name).ok_or_else(|| bad(CMD, format!("unknown paper size `{name}`")))?;
            Some(paper.to_string())
        }
    };
    let margin_src = p.get("margins").filter(|m| m.is_object()).unwrap_or(p);
    let mut margins: [Option<f32>; 6] = [None; 6];
    for (i, key) in ["left", "right", "top", "bottom", "header", "footer"].iter().enumerate() {
        if let Some(v) = f64_param(margin_src, key).or_else(|| f64_param(p, key)) {
            if !v.is_finite() || v < 0.0 {
                return Err(bad(CMD, format!("margin `{key}` must be a non-negative number of inches")));
            }
            margins[i] = Some(v.min(20.0) as f32);
        }
    }
    let parse_rows = |key: &str| -> Result<Option<Option<(u32, u32)>>> {
        match p.get(key) {
            None => Ok(None),
            Some(Json::Null) => Ok(Some(None)),
            Some(Json::String(t)) if t.trim().is_empty() => Ok(Some(None)),
            Some(Json::String(t)) => {
                let r = RangeRef::parse(split_sheet(t).1).ok_or_else(|| bad(CMD, format!("`{key}` is not a row range: `{t}`")))?;
                Ok(Some(Some((r.start.row, r.end.row))))
            }
            Some(_) => Err(bad(CMD, format!("`{key}` must be text like \"1:2\""))),
        }
    };
    let parse_cols = |key: &str| -> Result<Option<Option<(u32, u32)>>> {
        match p.get(key) {
            None => Ok(None),
            Some(Json::Null) => Ok(Some(None)),
            Some(Json::String(t)) if t.trim().is_empty() => Ok(Some(None)),
            Some(Json::String(t)) => {
                let r = RangeRef::parse(split_sheet(t).1).ok_or_else(|| bad(CMD, format!("`{key}` is not a column range: `{t}`")))?;
                Ok(Some(Some((r.start.col, r.end.col))))
            }
            Some(_) => Err(bad(CMD, format!("`{key}` must be text like \"A:B\""))),
        }
    };
    let title_rows = parse_rows("titleRows")?;
    let title_cols = parse_cols("titleCols")?;
    let print_area = match p.get("printArea") {
        None => None,
        Some(Json::Null) => Some(None),
        Some(Json::String(t)) if t.trim().is_empty() => Some(None),
        Some(Json::String(t)) => Some(Some(RangeRef::parse(split_sheet(t).1).ok_or_else(|| bad(CMD, format!("`printArea` is not a range: `{t}`")))?)),
        Some(_) => return Err(bad(CMD, "`printArea` must be a range like \"A1:F50\"")),
    };
    let row_breaks: Option<Vec<u32>> = p.get("rowBreaks").and_then(Json::as_array).map(|a| {
        let mut v: Vec<u32> = a
            .iter()
            .filter_map(|x| x.as_u64().or_else(|| x.as_str().and_then(|t| t.trim().parse().ok())))
            .filter(|r| *r >= 2 && *r <= MAX_ROWS as u64)
            .map(|r| r as u32 - 1)
            .take(1026)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    });
    let col_breaks: Option<Vec<u32>> = p.get("colBreaks").and_then(Json::as_array).map(|a| {
        let mut v: Vec<u32> = a
            .iter()
            .filter_map(|x| match x {
                Json::String(t) => gridcraft_core::letters_to_col(t.trim().trim_start_matches('$')),
                Json::Number(n) => n.as_u64().filter(|c| *c >= 2 && *c <= MAX_COLS as u64).map(|c| c as u32 - 1),
                _ => None,
            })
            .filter(|c| *c >= 1)
            .take(1026)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    });
    let scale = f64_param(p, "scale").filter(|v| v.is_finite()).map(|v| v.clamp(10.0, 400.0).round() as u16);
    let fit_w = p.get("fitWidth").map(|v| v.as_u64().unwrap_or(0).min(32767) as u16);
    let fit_h = p.get("fitHeight").map(|v| v.as_u64().unwrap_or(0).min(32767) as u16);
    let fit_page = bool_param(p, "fitToPage");
    let header = str_param(p, "header").map(|t| t.chars().take(255).collect::<String>());
    let footer = str_param(p, "footer").map(|t| t.chars().take(255).collect::<String>());
    let flags = [("centerH", 0usize), ("centerV", 1), ("gridlines", 2), ("headings", 3), ("excluded", 4)].map(|(k, i)| (i, bool_param(p, k)));
    edit(s, |cx| {
        let pr = &mut cx.sheet_mut(si)?.print;
        if let Some(o) = orientation {
            pr.orientation = o;
        }
        if let Some(pp) = &paper {
            pr.paper = pp.clone();
        }
        for (i, m) in margins.iter().enumerate() {
            if let (Some(v), Some(slot)) = (m, pr.margins.get_mut(i)) {
                *slot = *v;
            }
        }
        if let Some(sc) = scale {
            pr.scale = sc;
            pr.fit_to = None;
        }
        if fit_w.is_some() || fit_h.is_some() {
            let (cw, ch) = pr.fit_to.unwrap_or((1, 1));
            pr.fit_to = Some((fit_w.unwrap_or(cw), fit_h.unwrap_or(ch)));
        }
        match fit_page {
            Some(true) if fit_w.is_none() && fit_h.is_none() => pr.fit_to = Some((1, 1)),
            Some(false) => pr.fit_to = None,
            Some(true) | None => {}
        }
        for (i, v) in flags {
            if let Some(v) = v {
                match i {
                    0 => pr.center_h = v,
                    1 => pr.center_v = v,
                    2 => pr.gridlines = v,
                    3 => pr.headings = v,
                    _ => pr.excluded = v,
                }
            }
        }
        if let Some(draft) = bool_param(p, "draft") {
            pr.draft = draft;
        }
        if let Some(h) = &header {
            pr.header = h.clone();
        }
        if let Some(f) = &footer {
            pr.footer = f.clone();
        }
        if let Some(a) = print_area {
            pr.print_area = a;
        }
        if let Some(t) = title_rows {
            pr.title_rows = t;
        }
        if let Some(t) = title_cols {
            pr.title_cols = t;
        }
        if let Some(b) = &row_breaks {
            pr.row_breaks = b.clone();
        }
        if let Some(b) = &col_breaks {
            pr.col_breaks = b.clone();
        }
        if let Some(o) = page_order {
            pr.page_order = o;
        }
        Ok(())
    })?;
    let pr = s.doc()?.wb.sheet(si).map(|sh| sh.print.clone()).unwrap_or_default();
    Ok(serde_json::to_value(&pr).unwrap_or(Json::Null))
}

#[cfg(test)]
mod tests;
