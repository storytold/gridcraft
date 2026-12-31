//! VBA uses the same page model, renderer and application spooler as File > Print.
use super::{Json, Result, Session, bad, json};
use crate::cmd::print;
use gridcraft_model::{Orientation, PageOrder};
fn argument(args: &Json) -> Result<&Json> {
    args.as_array()
        .filter(|a| a.len() == 1)
        .and_then(|a| a.first())
        .filter(|p| p.is_object())
        .ok_or_else(|| bad("host/sync", "invalid print arguments"))
}
const PAPERS: &[(i64, &str)] =
    &[(1, "Letter"), (5, "Legal"), (9, "A4"), (8, "A3"), (11, "A5"), (3, "Tabloid"), (7, "Executive"), (4, "Ledger"), (12, "B4"), (13, "B5")];
fn header_part(p: &str) -> Option<(bool, usize)> {
    Some((
        p.ends_with("footer"),
        match p {
            "leftheader" | "leftfooter" => 0,
            "centerheader" | "centerfooter" => 1,
            "rightheader" | "rightfooter" => 2,
            _ => return None,
        },
    ))
}
pub(super) fn page_setup(s: &mut Session, si: usize, args: &Json) -> Result<Json> {
    let a = argument(args)?;
    let p = a.get("property").and_then(Json::as_str).ok_or_else(|| bad("host/sync", "missing PageSetup property"))?;
    let pr = s.doc()?.wb.sheet(si).ok_or_else(|| bad("host/sync", "unknown sheet"))?.print.clone();
    if let Some(v) = a.get("value") {
        let mut params = json!({"sheet":si});
        let integer = || v.as_i64().ok_or_else(|| bad("host/sync", "expected integer"));
        let boolean = || v.as_bool().ok_or_else(|| bad("host/sync", "expected boolean"));
        let text = || v.as_str().filter(|v| v.len() <= 4096).ok_or_else(|| bad("host/sync", "expected bounded text"));
        match p {
            "orientation" => {
                params["orientation"] = json!(match integer()? {
                    1 => "portrait",
                    2 => "landscape",
                    _ => return Err(bad("host/sync", "invalid orientation")),
                })
            }
            "papersize" => {
                params["paper"] =
                    json!(PAPERS.iter().find(|(n, _)| Some(*n) == v.as_i64()).ok_or_else(|| bad("host/sync", "unsupported paper size"))?.1)
            }
            "zoom" => {
                if v == &json!(false) {
                    let (w, h) = pr.fit_to.or(pr.inactive_fit_to).unwrap_or((1, 1));
                    params["fitWidth"] = json!(w);
                    params["fitHeight"] = json!(h);
                } else {
                    let n = integer()?;
                    if !(10..=400).contains(&n) {
                        return Err(bad("host/sync", "Zoom must be 10..400 or False"));
                    }
                    params["scale"] = json!(n);
                }
            }
            "fittopageswide" | "fittopagestall" => {
                let n = if v == &json!(false) { 0 } else { integer()? };
                if !(0..=32767).contains(&n) {
                    return Err(bad("host/sync", "invalid fit count"));
                }
                params[if p == "fittopageswide" { "fitWidth" } else { "fitHeight" }] = json!(n);
                if pr.fit_to.is_none() {
                    params["fitToPage"] = json!(false);
                }
            }
            "printarea" | "printtitlerows" | "printtitlecolumns" => {
                let t = text()?;
                if t.contains('!') || t.contains(',') {
                    return Err(bad("host/sync", "use one unqualified print range"));
                }
                if !t.is_empty() && p != "printarea" {
                    let range = gridcraft_core::RangeRef::parse(t).ok_or_else(|| bad("host/sync", "invalid print title range"))?;
                    if p == "printtitlerows" && (range.start.col != 0 || range.end.col != gridcraft_core::MAX_COLS - 1)
                        || p == "printtitlecolumns" && (range.start.row != 0 || range.end.row != gridcraft_core::MAX_ROWS - 1)
                    {
                        return Err(bad("host/sync", "print titles require complete rows or columns"));
                    }
                }
                params[match p {
                    "printarea" => "printArea",
                    "printtitlerows" => "titleRows",
                    _ => "titleCols",
                }] = json!(t);
            }
            "centerhorizontally" | "centervertically" | "printgridlines" | "printheadings" => {
                params[match p {
                    "centerhorizontally" => "centerH",
                    "centervertically" => "centerV",
                    "printgridlines" => "gridlines",
                    _ => "headings",
                }] = json!(boolean()?)
            }
            "order" => {
                params["pageOrder"] = json!(match integer()? {
                    1 => "downThenOver",
                    2 => "overThenDown",
                    _ => return Err(bad("host/sync", "invalid page order")),
                })
            }
            _ if header_part(p).is_some() => {
                let (footer, index) = header_part(p).ok_or_else(|| bad("host/sync", "invalid header"))?;
                let mut sections = print::split_header_footer(if footer { &pr.footer } else { &pr.header });
                sections[index] = text()?.into();
                let joined = print::join_header_footer(&sections);
                if joined.encode_utf16().count() > 255 {
                    return Err(bad("host/sync", "header/footer exceeds 255 characters"));
                }
                params[if footer { "footer" } else { "header" }] = json!(joined);
            }
            _ if p.ends_with("margin") => {
                let key = match p {
                    "leftmargin" => "left",
                    "rightmargin" => "right",
                    "topmargin" => "top",
                    "bottommargin" => "bottom",
                    "headermargin" => "header",
                    "footermargin" => "footer",
                    _ => return Err(bad("host/sync", "unsupported PageSetup property")),
                };
                let n = v
                    .as_f64()
                    .filter(|n| n.is_finite() && (0.0..=720.0).contains(n))
                    .ok_or_else(|| bad("host/sync", "margin must be 0..720 points"))?;
                params["margins"] = json!({key:n/72.0});
            }
            _ => return Err(bad("host/sync", "unsupported PageSetup property")),
        }
        if s.doc()?.wb.sheet(si).is_some_and(|sh| sh.protection.is_some()) {
            return Err(bad("host/sync", "worksheet is protected"));
        }
        s.execute("pageLayout.pageSetup", params)?;
        return Ok(Json::Null);
    }
    Ok(match p {
        "orientation" => json!(if pr.orientation == Orientation::Portrait { 1 } else { 2 }),
        "papersize" => json!(
            PAPERS.iter().find(|(_, name)| name.eq_ignore_ascii_case(&pr.paper)).ok_or_else(|| bad("host/sync", "paper size has no VBA mapping"))?.0
        ),
        "zoom" => {
            if pr.fit_to.is_some() {
                json!(false)
            } else {
                json!(pr.scale)
            }
        }
        "fittopageswide" => json!(pr.fit_to.or(pr.inactive_fit_to).unwrap_or((1, 1)).0),
        "fittopagestall" => json!(pr.fit_to.or(pr.inactive_fit_to).unwrap_or((1, 1)).1),
        "printarea" => json!(
            pr.print_area
                .map(|r| format!(
                    "${}${}:${}${}",
                    gridcraft_core::col_to_letters(r.start.col),
                    r.start.row + 1,
                    gridcraft_core::col_to_letters(r.end.col),
                    r.end.row + 1
                ))
                .unwrap_or_default()
        ),
        "printtitlerows" => json!(pr.title_rows.map(|(a, b)| format!("${}:${}", a + 1, b + 1)).unwrap_or_default()),
        "printtitlecolumns" => json!(
            pr.title_cols.map(|(a, b)| format!("${}:${}", gridcraft_core::col_to_letters(a), gridcraft_core::col_to_letters(b))).unwrap_or_default()
        ),
        "centerhorizontally" => json!(pr.center_h),
        "centervertically" => json!(pr.center_v),
        "printgridlines" => json!(pr.gridlines),
        "printheadings" => json!(pr.headings),
        "order" => json!(if pr.page_order == PageOrder::DownThenOver { 1 } else { 2 }),
        _ if header_part(p).is_some() => {
            let (footer, index) = header_part(p).ok_or_else(|| bad("host/sync", "invalid header"))?;
            json!(print::split_header_footer(if footer { &pr.footer } else { &pr.header })[index])
        }
        _ => {
            let index = match p {
                "leftmargin" => 0,
                "rightmargin" => 1,
                "topmargin" => 2,
                "bottommargin" => 3,
                "headermargin" => 4,
                "footermargin" => 5,
                _ => return Err(bad("host/sync", "unsupported PageSetup property")),
            };
            json!(f64::from(pr.margins[index]) * 72.0)
        }
    })
}
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn print(s: &mut Session, t: super::Target, args: &Json) -> Result<Json> {
    use super::Target;
    use print::PrintOptions;
    let p = argument(args)?;
    let preview = p.get("preview").and_then(Json::as_bool).unwrap_or(false);
    let to_file = p.get("toFile").and_then(Json::as_bool).unwrap_or(false);
    if preview && to_file {
        return Err(bad("host/sync", "Preview and PrintToFile cannot be combined"));
    }
    if !to_file && (preview && !s.vba.preview_available || !preview && !s.vba.print_available) {
        return Err(bad("host/sync", "printing requires an application print service; use an authorized PDF path in the CLI"));
    }
    let copies = p
        .get("copies")
        .map(|v| v.as_u64().filter(|n| (1..=999).contains(n)).ok_or_else(|| bad("host/sync", "Copies must be 1..999")))
        .transpose()?
        .unwrap_or(1) as u32;
    if p.get("collate") == Some(&json!(false)) && copies > 1 {
        return Err(bad("host/sync", "uncollated copies are not supported"));
    }
    let d = s.doc()?;
    let mut wb = (*d.wb).clone();
    let opts = PrintOptions {
        all_sheets: matches!(t, Target::Workbook),
        ranges: if let Target::Range(_, r) = t { vec![r] } else { Vec::new() },
        fit_to_page: None,
        from: None,
        to: None,
    };
    let si = match t {
        Target::Sheet(si) | Target::Range(si, _) => si,
        Target::Workbook => wb.active_sheet(),
        _ => return Err(bad("host/sync", "invalid print object")),
    };
    wb.set_active_sheet(si);
    if p.get("ignoreAreas") == Some(&json!(true)) {
        for sh in &mut wb.sheets {
            std::sync::Arc::make_mut(sh).print.print_area = None;
        }
    }
    let mut layouts = print::layouts(&wb, &opts);
    let total: usize = layouts.iter().map(|l| l.pages.len()).sum();
    let page = |key: &str, default: usize| -> Result<usize> {
        p.get(key)
            .map(|v| {
                v.as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| *n >= 1 && *n <= total)
                    .ok_or_else(|| bad("host/sync", "page is outside print range"))
            })
            .transpose()
            .map(|v| v.unwrap_or(default))
    };
    let from = page("from", 1)?;
    let to = page("to", total)?;
    if total == 0 || from > to {
        return Err(bad("host/sync", "nothing to print or invalid page interval"));
    }
    let rendered = print::render_pdf_selection(&wb, &layouts, &d.display_title(), d.path.as_deref().unwrap_or(""), from..=to)?;
    if rendered.missing_arabic_font {
        s.ui_requests.push(crate::UiRequest::Message(
            "Some Arabic text could not be drawn in this PDF because no Noto Sans Arabic face was found for it.".into(),
        ));
    }
    let (bytes, pages) = (rendered.bytes, rendered.pages);
    let mut at = 0usize;
    for l in &mut layouts {
        l.pages.retain(|_| {
            at += 1;
            at >= from && at <= to
        });
    }

    if bytes.len() > 16 << 20 {
        return Err(bad("host/sync", "print PDF exceeds 16 MiB"));
    }
    let printer = p.get("printer").and_then(Json::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
    if printer.as_ref().is_some_and(|s| s.len() > 1024 || s.contains('\0')) {
        return Err(bad("host/sync", "invalid printer name"));
    }
    let path = if to_file {
        let path = p
            .get("path")
            .and_then(Json::as_str)
            .filter(|s| std::path::Path::new(s).extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")))
            .ok_or_else(|| bad("host/sync", "PrintToFile requires an authorized .pdf PrToFileName"))?;
        super::workbook::permit(s, path)?;
        Some(path.into())
    } else {
        None
    };
    let uid = s.doc()?.uid;
    let job = crate::VbaPrintJob { bytes, preview, copies, printer, pages, workbook: std::sync::Arc::new(wb), layouts };
    super::workbook::queue_print(s, uid, job, path)?;
    Ok(json!({"queued":true,"pages":pages}))
}
