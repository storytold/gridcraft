//! Self-contained extensions (`<extLst><ext>`) of the workbook and its sheets, kept on save.
//!
//! An extension is kept only when its URI is on an allowlist of entries that are one element
//! holding attributes and nothing else: no children, no text, no relationship ids, no references
//! to cells, names or parts GridCraft renumbers. They are rebuilt from the parsed element with the
//! schema's attributes only, in source order. Extensions that point at other content (slicer
//! caches and lists, timelines, the data model, PivotTable caches, Google Sheets custom data with
//! its `r:id`) are left out: GridCraft rewrites or drops what they point at. Extensions GridCraft
//! models itself (x14 conditional formats, data validations, sparklines) are read into the model
//! and written by the sheet writer, never kept here. Empty timeline-cache markers are ignored.
//! Every other extension is dropped and counted in a read warning.
//!
//! Kept extensions go into the owner's [`Preserved`] as elements of slot `"ext"`: the workbook's
//! are written by `write.rs`, a sheet's after the extensions the sheet writer emits, skipping any
//! URI it already wrote.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::Arc;

use gridcraft_model::{IndirectReferenceSyntax, Preserved, PreservedXml, Sheet};

use crate::read::Ctx;
use crate::xml::{El, esc_attr};

/// One allowlisted extension: its URI, the single element it holds and that element's attributes.
struct Allowed {
    uri: &'static str,
    prefix: &'static str,
    ns: &'static str,
    el: &'static str,
    attrs: &'static [&'static str],
}

const NS_X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const NS_X15: &str = "http://schemas.microsoft.com/office/spreadsheetml/2010/11/main";
const NS_XLWCV: &str = "http://schemas.microsoft.com/office/spreadsheetml/2024/workbookCompatibilityVersion";
/// Excel for Mac 2011 extensions; older files use the namespace itself as the URI.
const NS_MX: &str = "http://schemas.microsoft.com/office/mac/excel/2008/main";

/// The workbook's timelineCacheRefs extension ([MS-XLSX] §2.2.4.11).
const TIMELINE_CACHE_REFS_URI: &str = "{D0CA8CA8-9F24-4464-BF8E-62219DCF47F9}";

/// The workbook extension listing the calculation features the saved values were computed with.
/// Excel needs it, with `<fileVersion>`, to trust the saved values (#799).
pub(crate) const CALC_FEATURES_URI: &str = "{B58B0392-4F1F-4190-BB64-5DF3571DCE5F}";
const NS_CALC_FEATURES: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/calcfeatures";
pub(crate) const LIBREOFFICE_CALC_URI: &str = "{7626C862-2A13-11E5-B345-FEFF819CDC9F}";
const NS_LIBREOFFICE: &str = "http://schemas.libreoffice.org/";

/// Kept workbook extensions.
const WORKBOOK: &[Allowed] = &[
    // x15:workbookPr (CT_WorkbookPr in the 2010/11 schema).
    Allowed { uri: "{140A7094-0E35-4892-8432-C4D2E57EDEB5}", prefix: "x15", ns: NS_X15, el: "workbookPr", attrs: &["chartTrackingRefBase"] },
    // x14:workbookPr (CT_WorkbookPr in the 2009/9 schema).
    Allowed {
        uri: "{79F54976-1DA5-4618-B147-4CDE4B953A38}",
        prefix: "x14",
        ns: NS_X14,
        el: "workbookPr",
        attrs: &["defaultImageDpi", "discardImageEditData", "accuracyVersion"],
    },
    // The workbook compatibility version Excel 365 stamps.
    Allowed { uri: "{D14903EA-33C4-47F7-8F05-3474C54BE107}", prefix: "xlwcv", ns: NS_XLWCV, el: "version", attrs: &["setVersion"] },
    // Excel for Mac architecture flags.
    Allowed { uri: "{7523E5D3-25F3-A5E0-1632-64F254C22452}", prefix: "mx", ns: NS_MX, el: "ArchID", attrs: &["Flags"] },
    Allowed { uri: NS_MX, prefix: "mx", ns: NS_MX, el: "ArchID", attrs: &["Flags"] },
];

/// Kept sheet extensions.
const SHEET: &[Allowed] = &[
    // Excel for Mac page layout view settings.
    Allowed { uri: "{64002731-A6B0-56B0-2670-7721B7C09600}", prefix: "mx", ns: NS_MX, el: "PLV", attrs: &["Mode", "OnePage", "WScale"] },
    Allowed { uri: NS_MX, prefix: "mx", ns: NS_MX, el: "PLV", attrs: &["Mode", "OnePage", "WScale"] },
];

/// Sheet extension elements the sheet reader models (x14 conditional formats, data validations,
/// sparklines).
const SHEET_MODELLED: &[&str] = &["conditionalFormattings", "dataValidations", "sparklineGroups"];

/// Longest attribute value kept (the kept attributes are flags and small numbers).
const MAX_VALUE: usize = 32;
/// Most dropped URIs named in one warning.
const MAX_NAMED: usize = 5;

/// The `uri` attribute of `ext`, trimmed.
fn uri(ext: &El) -> &str {
    ext.attr("uri").unwrap_or("").trim()
}

/// `ext` rebuilt from `table` when it is allowlisted and self-contained.
fn rebuild(ext: &El, table: &[Allowed]) -> Option<String> {
    let u = uri(ext);
    let a = table.iter().find(|a| a.uri.eq_ignore_ascii_case(u))?;
    // Exactly one element, the expected one, holding attributes only.
    let [el] = ext.children.as_slice() else { return None };
    if el.name != a.el || !el.children.is_empty() || !el.text.trim().is_empty() || !ext.text.trim().is_empty() {
        return None;
    }
    let mut x = format!("<ext uri=\"{}\" xmlns:{p}=\"{}\"><{p}:{}", a.uri, a.ns, a.el, p = a.prefix);
    for name in a.attrs {
        if let Some(v) = el.attr(name).map(str::trim)
            && !v.is_empty()
            && v.len() <= MAX_VALUE
            && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            let _ = write!(x, " {name}=\"{}\"", esc_attr(v));
        }
    }
    x.push_str("/></ext>");
    Some(x)
}

/// Read the reference-string setting by namespace, independent of the prefix in the file.
pub(crate) fn libreoffice_ref_syntax(workbook: &El, bytes: &[u8]) -> Option<IndirectReferenceSyntax> {
    let list = workbook.child("extLst")?;
    if list.kids("ext").filter(|ext| uri(ext).eq_ignore_ascii_case(LIBREOFFICE_CALC_URI)).count() != 1 {
        return None;
    }
    // The ordinary workbook reader discards namespaces. Check only candidate workbooks again
    // with the shared namespace-aware parser, so lookalike elements cannot gain this meaning.
    let canonical = craft_xml::Canonical::new(&[
        ("s", "http://schemas.openxmlformats.org/spreadsheetml/2006/main"),
        ("s", "http://purl.oclc.org/ooxml/spreadsheetml/main"),
        ("loext", NS_LIBREOFFICE),
    ]);
    let book = craft_xml::Options::canonical(&canonical).strict().parse(bytes).ok()?;
    if book.name != "s:workbook" {
        return None;
    }
    book.child("s:extLst")?.children("s:ext").find_map(|ext| {
        if ext.attrs.len() != 1 || !ext.attr("uri")?.trim().eq_ignore_ascii_case(LIBREOFFICE_CALC_URI) || !ext.text().trim().is_empty() {
            return None;
        }
        let child = ext.child("loext:extCalcPr")?;
        if ext.elements().count() != 1 || child.attrs.len() != 1 || child.elements().next().is_some() || !child.text().trim().is_empty() {
            return None;
        }
        let syntax = child.attr("stringRefSyntax")?.trim();
        match syntax {
            "ExcelA1" => Some(IndirectReferenceSyntax::ExcelA1),
            "ExcelR1C1" => Some(IndirectReferenceSyntax::ExcelR1C1),
            "CalcA1" => Some(IndirectReferenceSyntax::CalcA1),
            "CalcA1ExcelA1" => Some(IndirectReferenceSyntax::CalcA1ExcelA1),
            "Unspecified" => Some(IndirectReferenceSyntax::Unspecified),
            _ => None,
        }
    })
}

pub(crate) fn reference_syntax_extension(syntax: IndirectReferenceSyntax) -> String {
    let syntax = match syntax {
        IndirectReferenceSyntax::ExcelA1 => "ExcelA1",
        IndirectReferenceSyntax::ExcelR1C1 => "ExcelR1C1",
        IndirectReferenceSyntax::CalcA1 => "CalcA1",
        IndirectReferenceSyntax::CalcA1ExcelA1 => "CalcA1ExcelA1",
        IndirectReferenceSyntax::Unspecified => "Unspecified",
    };
    format!(r#"<ext uri="{LIBREOFFICE_CALC_URI}" xmlns:loext="{NS_LIBREOFFICE}"><loext:extCalcPr stringRefSyntax="{syntax}"/></ext>"#)
}

/// The calcFeatures extension rebuilt: the feature names only.
fn calc_features(ext: &El) -> Option<String> {
    let c = ext.child("calcFeatures")?;
    let mut x = format!("<ext uri=\"{CALC_FEATURES_URI}\" xmlns:xcalcf=\"{NS_CALC_FEATURES}\"><xcalcf:calcFeatures>");
    for name in c.kids("feature").filter_map(|f| f.attr("name")) {
        let _ = write!(x, "<xcalcf:feature name=\"{}\"/>", esc_attr(name));
    }
    x.push_str("</xcalcf:calcFeatures></ext>");
    Some(x)
}

/// Adds `uri` to the dropped list once.
fn dropped(list: &mut Vec<String>, uri: &str) {
    let u = if uri.is_empty() { "(no URI)".to_string() } else { uri.to_string() };
    if !list.iter().any(|d| d.eq_ignore_ascii_case(&u)) {
        list.push(u);
    }
}

/// The read warning naming the dropped extension URIs of `owner` ("the workbook", "sheet \"A\"").
fn warn_dropped(cx: &mut Ctx<'_>, owner: &str, list: &[String]) {
    if list.is_empty() {
        return;
    }
    let mut named = list.iter().take(MAX_NAMED).cloned().collect::<Vec<_>>().join(", ");
    if list.len() > MAX_NAMED {
        let _ = write!(named, " and {} more", list.len() - MAX_NAMED);
    }
    let n = list.len();
    cx.warn(format!(
        "{owner}: {n} Excel extension{} GridCraft does not model {} dropped ({named})",
        if n == 1 { "" } else { "s" },
        if n == 1 { "was" } else { "were" }
    ));
}

/// Keeps the workbook's calcFeatures and allowlisted extensions from `ext_lst` (the workbook's
/// `<extLst>`), in source order, as elements of slot `"ext"` of `p`; warns about the others.
///
/// `data_model` is the data model's declaration, cut from the workbook text already read
/// ([`data_model_ext`]): keeping it must not reread the part against the package's byte budget,
/// or a package whose earlier reads used the budget up would silently lose the declaration while
/// the model part itself stays.
pub(crate) fn keep_workbook(cx: &mut Ctx<'_>, data_model: Option<&str>, ext_lst: Option<&El>, has_reference_syntax: bool, p: &mut Preserved) {
    let Some(list) = ext_lst else { return };
    let mut kept: Vec<String> = vec![];
    let mut lost = vec![];
    for ext in list.kids("ext") {
        let u = uri(ext);
        // Some exporters leave the marker behind after removing the timelines. An ext
        // with only the URI contains no references, so there is nothing to warn about.
        if u.eq_ignore_ascii_case(TIMELINE_CACHE_REFS_URI) && ext.attrs.len() == 1 && ext.children.is_empty() && ext.text.trim().is_empty() {
            continue;
        }
        if kept.iter().any(|k| k.eq_ignore_ascii_case(u)) {
            continue;
        }
        // The data model's extension names the model's tables and relationships, which cannot be
        // rebuilt from an allowlist but are read back by `pivot_model`: it is carried through
        // verbatim, in its source position, so a reopen-and-save keeps the model's declaration.
        // Only the extension at the data model's own URI is that declaration: a vendor extension
        // with a `dataModel` child of its own is not, and is dropped like any unknown extension.
        if ext.child("dataModel").is_some() && uri(ext).eq_ignore_ascii_case(crate::pivot_model::EXT_DATA_MODEL) {
            match data_model {
                Some(x) => {
                    kept.push(u.to_string());
                    p.elements.push(PreservedXml { slot: "ext".into(), xml: x.to_string() });
                }
                None => dropped(&mut lost, u),
            }
            continue;
        }
        let x = if u.eq_ignore_ascii_case(CALC_FEATURES_URI) {
            calc_features(ext)
        } else if u.eq_ignore_ascii_case(LIBREOFFICE_CALC_URI) {
            if !has_reference_syntax {
                dropped(&mut lost, u);
            }
            continue;
        } else {
            rebuild(ext, WORKBOOK)
        };
        match x {
            Some(x) => {
                kept.push(u.to_string());
                p.elements.push(PreservedXml { slot: "ext".into(), xml: x });
            }
            None => dropped(&mut lost, u),
        }
    }
    warn_dropped(cx, "the workbook", &lost);
}

/// The `<ext>` element of the workbook text that holds the data model's declaration, verbatim,
/// with the prefix the model element uses bound on it when the source declared it further up.
///
/// The element is selected from XML events over the text, never by searching raw markup: a
/// commented-out `<ext>` (or one inside CDATA) is text, not an element, and copying it would
/// write a different declaration than the parsed tree [`keep_workbook`] selected. The copy spans
/// exactly that element, `workbook` → `extLst` → the extension at the data model's URI with a
/// direct child in the x15 namespace — a vendor extension with a `dataModel` child of its own is
/// not the declaration, whatever prefix it spells it with.
///
/// The bytes are the workbook part's text as already read: extracting the declaration must not
/// read the package again, or a spent byte budget would drop the declaration of a model the save
/// still keeps. The reader's attribute limits are lifted to the workbook parser's: it has already
/// accepted these bytes, and a workbook with more namespace declarations than the event reader's
/// per-tag cap must not lose the declaration it kept.
pub(crate) fn data_model_ext(bytes: &[u8]) -> Option<String> {
    let utf8 = crate::xml::to_utf8(bytes);
    let text = String::from_utf8_lossy(&utf8);
    let opts =
        craft_xml::Options { limits: craft_xml::Limits { max_attrs: usize::MAX, ..craft_xml::Limits::DEFAULT }, ..craft_xml::Options::default() };
    let mut events = opts.events(text.as_bytes());
    // The open elements' names as written, and the `xmlns` declarations in scope at each: a
    // prefix resolves against the nearest binding, not against the workbook root alone.
    let mut open: Vec<String> = Vec::new();
    let mut scopes: Vec<HashMap<String, String>> = Vec::new();
    // A candidate is the `<ext>` whose copy is pending: (start offset, its depth, the namespace
    // scope at it, whether it holds a direct dataModel child in the x15 namespace).
    let mut candidate: Option<(usize, usize, HashMap<String, String>, bool)> = None;
    while let Some(event) = events.next().ok()? {
        match event {
            craft_xml::Event::Start { name, attrs } => {
                let decls = attrs
                    .iter()
                    .filter_map(|(k, v)| match k.as_str() {
                        "xmlns" => Some((String::new(), v.clone())),
                        _ => k.strip_prefix("xmlns:").map(|p| (p.to_string(), v.clone())),
                    })
                    .collect::<HashMap<_, _>>();
                if candidate.is_none()
                    && open.len() == 2
                    && local_name(&open[0]) == "workbook"
                    && local_name(&open[1]) == "extLst"
                    && name == "ext"
                    && attrs.iter().any(|(k, v)| k == "uri" && v.eq_ignore_ascii_case(crate::pivot_model::EXT_DATA_MODEL))
                {
                    candidate = Some((events.span().start, open.len(), merged(&scopes, &decls), false));
                } else if let Some((_, depth, scope, has)) = &mut candidate
                    && open.len() == *depth + 1
                    && local_name(&name) == "dataModel"
                    && !*has
                    && resolves_to_x15(scope, &decls, &name)
                {
                    *has = true;
                }
                scopes.push(decls);
                open.push(name);
            }
            craft_xml::Event::End { name } => {
                if let Some((start, depth, ref scope, has)) = candidate
                    && open.len() == depth + 1
                    && name == "ext"
                {
                    let fragment = if has { bound_fragment(&text, start, events.span().end, scope) } else { None };
                    candidate = None;
                    if let Some(fragment) = fragment {
                        return Some(fragment);
                    }
                }
                scopes.pop();
                open.pop();
            }
            _ => {}
        }
    }
    None
}

/// The declarations of `scopes` (outermost first) with `decls` on top: the nearest binding of a
/// prefix wins, as XML resolves it at the element it is used on.
fn merged(scopes: &[HashMap<String, String>], decls: &HashMap<String, String>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for scope in scopes {
        out.extend(scope.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    out.extend(decls.iter().map(|(k, v)| (k.clone(), v.clone())));
    out
}

/// Whether `name` (with its prefix, or the default namespace without one) resolves to the x15
/// namespace: any prefix bound to x15 spells the declaration, `x15:` or another, with the
/// declarations on `name`'s own tag beating the ones in `scope`.
fn resolves_to_x15(scope: &HashMap<String, String>, decls: &HashMap<String, String>, name: &str) -> bool {
    let prefix = name.split_once(':').map(|(p, _)| p).unwrap_or("");
    decls.get(prefix).or_else(|| scope.get(prefix)).is_some_and(|uri| uri == NS_X15)
}

/// The element from `start` to `end` of `text`, with every prefix it uses bound on it: the saved
/// workbook root binds only the main and `r` namespaces, so a prefix the source binds further down
/// (on `extLst`, say, shadowing the workbook's own binding of the same prefix) is redeclared on
/// the kept fragment with the URI in force at the source `<ext>`.
fn bound_fragment(text: &str, start: usize, end: usize, scope: &HashMap<String, String>) -> Option<String> {
    let mut xml = text.get(start..end)?.to_string();
    for prefix in used_prefixes(&xml) {
        if declares_prefix(&xml, &prefix) {
            continue;
        }
        let uri = scope.get(&prefix).cloned().unwrap_or_else(|| NS_X15.to_string());
        xml.insert_str("<ext".len(), &format!(" xmlns:{prefix}=\"{uri}\""));
    }
    Some(xml)
}

/// The name without its namespace prefix (`x15:ext` → `ext`).
fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// Every namespace prefix the fragment uses in element or attribute names that needs a binding.
///
/// Only names are read: a colon in an attribute value (`name="FY 2024: Sales"`) or in an element's
/// text is not a prefix, and a `<` inside one cannot start a tag. The `xml` prefix is left out:
/// the XML recommendation binds it to its reserved URI, so a fragment using `xml:space` needs no
/// declaration, and adding one with the x15 fallback URI would make the saved workbook not
/// namespace-well-formed.
fn used_prefixes(fragment: &str) -> BTreeSet<String> {
    let mut prefixes = BTreeSet::new();
    let bytes = fragment.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        // Comments and CDATA hold text, not names.
        if fragment.get(i..).is_some_and(|rest| rest.starts_with("<!--")) {
            i = fragment.get(i..).and_then(|rest| rest.find("-->")).map_or(bytes.len(), |end| i + end + 3);
            continue;
        }
        if fragment.get(i..).is_some_and(|rest| rest.starts_with("<![CDATA[")) {
            i = fragment.get(i..).and_then(|rest| rest.find("]]>")).map_or(bytes.len(), |end| i + end + 3);
            continue;
        }
        i += 1;
        while bytes.get(i).is_some_and(|b| b.is_ascii_whitespace()) {
            i += 1;
        }
        if bytes.get(i) == Some(&b'/') {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && is_xml_name_byte(bytes[i]) {
            i += 1;
        }
        if let Some((prefix, _)) = fragment.get(name_start..i).unwrap_or_default().split_once(':')
            && !prefix.is_empty()
            && prefix != "xml"
        {
            prefixes.insert(prefix.to_string());
        }
        // The attributes, up to the tag's `>`; a quoted value is skipped whole.
        loop {
            while bytes.get(i).is_some_and(|b| b.is_ascii_whitespace()) {
                i += 1;
            }
            match bytes.get(i) {
                None => break,
                Some(b'>') => {
                    i += 1;
                    break;
                }
                Some(b'/') => {
                    i += 1;
                    continue;
                }
                _ => {}
            }
            let attr_start = i;
            while i < bytes.len() && is_xml_name_byte(bytes[i]) {
                i += 1;
            }
            if i == attr_start {
                // A stray byte that is not a name (a `?` or `!` declaration): move past it.
                i += 1;
                continue;
            }
            if let Some((prefix, _)) = fragment.get(attr_start..i).unwrap_or_default().split_once(':')
                && !prefix.is_empty()
                && prefix != "xmlns"
                && prefix != "xml"
            {
                prefixes.insert(prefix.to_string());
            }
            while bytes.get(i).is_some_and(|b| b.is_ascii_whitespace()) {
                i += 1;
            }
            if bytes.get(i) != Some(&b'=') {
                continue;
            }
            i += 1;
            while bytes.get(i).is_some_and(|b| b.is_ascii_whitespace()) {
                i += 1;
            }
            if let Some(&quote) = bytes.get(i).filter(|b| **b == b'"' || **b == b'\'') {
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
        }
    }
    prefixes
}

/// Whether `byte` can appear in an XML name (any non-ASCII byte continues one, so a name's slice
/// always ends on a character boundary).
fn is_xml_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':') || byte >= 0x80
}

/// Whether the opening tag of `xml` declares `xmlns:<prefix>`: the attribute name is matched
/// exactly, and whitespace around its `=` is allowed.
fn declares_prefix(xml: &str, prefix: &str) -> bool {
    let opener = xml.split('>').next().unwrap_or(xml);
    let attr = format!("xmlns:{prefix}");
    let bytes = opener.as_bytes();
    let mut from = 0;
    while let Some(at) = opener[from..].find(&attr) {
        let start = from + at;
        let end = start + attr.len();
        let name_ok = start == 0 || bytes[start - 1].is_ascii_whitespace();
        let mut i = end;
        while bytes.get(i).is_some_and(|b| b.is_ascii_whitespace()) {
            i += 1;
        }
        if name_ok && bytes.get(i) == Some(&b'=') {
            return true;
        }
        from = end;
    }
    false
}

/// While a sheet is read: keeps the allowlisted extension `ext` of its `<extLst>` until
/// [`keep_sheet`] attaches it, or counts it as dropped. Modelled extensions are left to the
/// sheet reader.
pub(crate) fn read_sheet_ext(cx: &mut Ctx<'_>, ext: &El) {
    if ext.children.iter().any(|c| SHEET_MODELLED.contains(&c.name.as_str())) {
        // The sheet reader keeps its modelled children; any other child of this extension is lost.
        if ext.children.iter().any(|c| !SHEET_MODELLED.contains(&c.name.as_str())) {
            dropped(&mut cx.sheet_exts_dropped, uri(ext));
        }
        return;
    }
    let u = uri(ext);
    if cx.sheet_exts.iter().any(|(k, _)| k.eq_ignore_ascii_case(u)) {
        return;
    }
    match rebuild(ext, SHEET) {
        Some(x) => cx.sheet_exts.push((u.to_string(), x)),
        None => dropped(&mut cx.sheet_exts_dropped, u),
    }
}

/// After a sheet is read: adds the extensions [`read_sheet_ext`] kept to `preserved` (the sheet's
/// other kept content), when unmodelled content is kept at all (`keep`), and warns about the
/// dropped ones.
pub(crate) fn keep_sheet(cx: &mut Ctx<'_>, name: &str, preserved: Option<Arc<Preserved>>, keep: bool) -> Option<Arc<Preserved>> {
    let exts = std::mem::take(&mut cx.sheet_exts);
    let mut lost = std::mem::take(&mut cx.sheet_exts_dropped);
    if !keep {
        for (u, _) in &exts {
            dropped(&mut lost, u);
        }
    }
    warn_dropped(cx, &format!("sheet \"{name}\""), &lost);
    if !keep || exts.is_empty() {
        return preserved;
    }
    let mut p = preserved.map(Arc::unwrap_or_clone).unwrap_or_default();
    p.elements.extend(exts.into_iter().map(|(_, xml)| PreservedXml { slot: "ext".into(), xml }));
    Some(Arc::new(p))
}

/// The kept extensions of `sheet`, minus those whose URI is in `written` (the `<ext>` elements the
/// sheet writer already emitted).
pub(crate) fn sheet_exts(sheet: &Sheet, written: &str) -> String {
    let Some(p) = sheet.preserved.as_deref() else { return String::new() };
    let lower = written.to_ascii_lowercase();
    let mut s = String::new();
    for e in p.elements.iter().filter(|e| e.slot == "ext") {
        let uri = e.xml.split('"').nth(1).unwrap_or("");
        if uri.is_empty() || !lower.contains(&format!("uri=\"{}\"", uri.to_ascii_lowercase())) {
            s.push_str(&e.xml);
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::parse;

    /// The data model's extension URI: only the extension at it carries the declaration.
    const MODEL_URI: &str = crate::pivot_model::EXT_DATA_MODEL;

    fn ext(x: &str) -> El {
        parse(x.as_bytes()).unwrap()
    }

    #[test]
    fn a_data_model_name_must_end_where_the_element_ends() {
        // `<dataModelVersion/>` is another element: only the exact name counts, as the direct
        // child of the extension at the data model's own URI, in the x15 namespace.
        let declaration = |body: &str| {
            let text = format!(r#"<workbook xmlns:x15="{NS_X15}"><extLst>{body}</extLst></workbook>"#);
            data_model_ext(text.as_bytes())
        };
        assert_eq!(declaration(&format!(r#"<ext uri="{MODEL_URI}"><x15:dataModelVersion/></ext>"#)), None);
        assert!(declaration(&format!(r#"<ext uri="{MODEL_URI}"><x15:dataModel/></ext>"#)).is_some());
        assert!(declaration(&format!(r#"<ext uri="{MODEL_URI}"><x15:dataModel ></x15:dataModel></ext>"#)).is_some());
        // A dataModel nested deeper than a direct child is not the tree's `ext.child`.
        assert_eq!(declaration(&format!(r#"<ext uri="{MODEL_URI}"><y><x15:dataModel/></y></ext>"#)), None);
        // Another extension's URI is not the declaration, even with an x15 child of its own.
        assert_eq!(declaration(r#"<ext uri="{10000000-0000-0000-0000-000000000000}"><x15:dataModel/></ext>"#), None);
        // An alternate prefix bound to x15 spells it too — on the child's own tag — an unbound one
        // does not.
        assert!(declaration(&format!(r#"<ext uri="{MODEL_URI}"><alt:dataModel xmlns:alt="{NS_X15}"/></ext>"#)).is_some());
        assert_eq!(declaration(&format!(r#"<ext uri="{MODEL_URI}"><alt:dataModel/></ext>"#)), None);
    }

    #[test]
    fn a_commented_out_extension_is_not_the_declaration() {
        // The comment holds the data model's own extension as text; the parsed tree never sees
        // it, so copying raw markup would keep the comment's content instead of the real one.
        let text = format!(
            r#"<workbook xmlns:x15="{NS_X15}"><extLst><!-- <ext uri="{MODEL_URI}"><x15:dataModel><x15:modelTables><x15:modelTable name="from-comment"/></x15:modelTables></x15:dataModel></ext> --><ext uri="{MODEL_URI}"><x15:dataModel><x15:modelTables><x15:modelTable name="real"/></x15:modelTables></x15:dataModel></ext></extLst></workbook>"#
        );
        let kept = data_model_ext(text.as_bytes()).expect("the real extension");
        assert!(kept.starts_with("<ext ") && kept.contains(&format!(r#"uri="{MODEL_URI}""#)), "{kept}");
        assert!(kept.contains(r#"name="real""#), "{kept}");
        assert!(!kept.contains("from-comment"), "{kept}");
    }

    #[test]
    fn a_self_closing_sibling_is_not_part_of_the_fragment() {
        let text = format!(
            r#"<workbook xmlns:x15="{NS_X15}"><extLst><ext uri="{{7523E5D3-25F3-A5E0-1632-64F254C22452}}"/><ext uri="{MODEL_URI}"><x15:dataModel><x15:modelTables/></x15:dataModel></ext></extLst></workbook>"#
        );
        let kept = data_model_ext(text.as_bytes()).expect("the declaration");
        assert!(kept.starts_with("<ext ") && kept.contains(&format!(r#"uri="{MODEL_URI}""#)), "{kept}");
        assert!(!kept.contains("7523E5D3"), "{kept}");
    }

    #[test]
    fn the_xml_prefix_needs_no_declaration() {
        // `xml:space` uses the reserved prefix: the XML recommendation binds it, so no
        // declaration is needed, and one with the x15 fallback URI would make the saved workbook
        // not namespace-well-formed.
        let text = format!(
            r#"<workbook xmlns:m="urn:m" xmlns:x15="{NS_X15}"><extLst><ext uri="{MODEL_URI}"><x15:dataModel xml:space="preserve" m:flag="1"><x15:modelTables/></x15:dataModel></ext></extLst></workbook>"#
        );
        let kept = data_model_ext(text.as_bytes()).expect("the declaration");
        assert!(kept.contains(r#"xml:space="preserve""#), "{kept}");
        assert!(!kept.contains("xmlns:xml"), "{kept}");
        assert!(kept.contains(r#"xmlns:m="urn:m""#), "an ordinary inherited prefix is still bound: {kept}");
        assert_eq!(used_prefixes(r#"<ext xml:space="preserve" m:x="1"/>"#), BTreeSet::from(["m".to_string()]));
    }

    #[test]
    fn every_prefix_the_kept_fragment_uses_gets_bound() {
        // Every prefix the fragment uses is bound from the namespace scope at the source `<ext>`
        // (the workbook root's declarations included), and only those: `r` is never used.
        let text = format!(
            r#"<workbook xmlns="urn:main" xmlns:r="urn:rel" xmlns:m="urn:m" xmlns:n="urn:n" xmlns:x15="{NS_X15}"><extLst><ext uri="{MODEL_URI}"><x15:dataModel m:flag="v"><n:modelTables/></x15:dataModel></ext></extLst></workbook>"#
        );
        let kept = data_model_ext(text.as_bytes()).expect("the declaration");
        assert!(kept.contains(r#"xmlns:m="urn:m""#), "{kept}");
        assert!(kept.contains(r#"xmlns:n="urn:n""#), "{kept}");
        assert!(kept.contains(&format!(r#"xmlns:x15="{NS_X15}""#)), "{kept}");
        assert!(!kept.contains("xmlns:r="), "an unused prefix is not copied: {kept}");
    }

    #[test]
    fn a_prefix_bound_nearer_the_source_shadows_the_workbook_s_binding() {
        // `extLst` rebinds `m` to x15 while the workbook binds it elsewhere: the fragment must
        // keep the binding in force at the source `<ext>`, not the workbook root's.
        let text = format!(
            r#"<workbook xmlns:m="urn:other" xmlns:x15="{NS_X15}"><extLst xmlns:m="{NS_X15}"><ext uri="{MODEL_URI}"><m:dataModel><m:modelTables/></m:dataModel></ext></extLst></workbook>"#
        );
        let kept = data_model_ext(text.as_bytes()).expect("the declaration");
        assert!(kept.contains(&format!(r#"xmlns:m="{NS_X15}""#)), "{kept}");
        assert!(!kept.contains("urn:other"), "{kept}");
    }

    #[test]
    fn prefixes_are_read_from_names_not_values_or_text() {
        // A model table's name is free text: `FY 2024: Sales` sits inside an attribute value and
        // its `2024` is not a namespace prefix (`xmlns:2024` is not even valid XML). Comments hold
        // text too, and a `<` inside one cannot start a tag.
        let fragment = r#"<ext uri="x"><m:dataModel><m:modelTable name="FY 2024: Sales"/><!-- <n:fake/> 9:00 --><m:caption>ratio 1 : 2</m:caption></m:dataModel></ext>"#;
        assert_eq!(used_prefixes(fragment), BTreeSet::from(["m".to_string()]));
        assert_eq!(used_prefixes(r#"<ext uri="x"><m:dataModel/></ext>"#), BTreeSet::from(["m".to_string()]));
        assert_eq!(used_prefixes(r#"<ext uri="x" foo:bar="1"><x:y/></ext>"#), BTreeSet::from(["foo".to_string(), "x".to_string()]));
    }

    #[test]
    fn whitespace_after_the_element_name_is_still_the_element() {
        // XML allows any whitespace between the name and its attributes.
        let text = format!("<workbook xmlns:x15=\"{NS_X15}\"><extLst><ext\n uri=\"{MODEL_URI}\"><x15:dataModel/></ext></extLst></workbook>");
        assert!(data_model_ext(text.as_bytes()).is_some());
    }

    #[test]
    fn the_data_model_extension_is_found_by_element_name_and_keeps_its_binding() {
        // Any prefix bound to the x15 namespace names the declaration; the `xmlns:` check must see
        // through whitespace around `=` so the binding is not declared twice.
        let text = format!(
            r#"<workbook xmlns:x15="{NS_X15}"><extLst><ext uri="{MODEL_URI}" xmlns:m="{NS_X15}"><m:dataModel><m:modelTables/></m:dataModel></ext></extLst></workbook>"#
        );
        let kept = data_model_ext(text.as_bytes()).expect("the declaration");
        assert!(kept.starts_with(&format!(r#"<ext uri="{MODEL_URI}""#)), "{kept}");
        assert!(declares_prefix(&kept, "m"));
        assert!(!declares_prefix(&kept, "mx"));
        assert_eq!(kept.matches("xmlns:m=").count(), 1, "the declared binding is not repeated: {kept}");
        // The declaration in the default namespace rather than a prefix, and a spaced
        // `xmlns:x15 = …` the literal `xmlns:x15=` check would miss.
        assert!(
            data_model_ext(format!(r#"<workbook><extLst><ext uri="{MODEL_URI}" xmlns="{NS_X15}"><dataModel/></ext></extLst></workbook>"#).as_bytes())
                .is_some()
        );
        let spaced = r#"<ext uri="x" xmlns:x15 = "{NS_X15}"><x15:dataModel/></ext>"#;
        assert!(declares_prefix(spaced, "x15"));
        assert!(!declares_prefix(r#"<ext uri="x" data-xmlns:x15="y"><x15:dataModel/></ext>"#, "x15"));
        // A prefix the fragment does not declare is bound from the scope at the source, once.
        let text = format!(
            r#"<workbook xmlns:m="urn:m" xmlns:x15="{NS_X15}"><extLst><ext uri="{MODEL_URI}"><x15:dataModel m:flag="1"/></ext></extLst></workbook>"#
        );
        let kept = data_model_ext(text.as_bytes()).expect("the declaration");
        assert_eq!(kept.matches(r#"xmlns:m="urn:m""#).count(), 1, "{kept}");
    }

    #[test]
    fn rebuilds_allowlisted_entries_only() {
        let x15 =
            ext(r#"<ext uri="{140a7094-0e35-4892-8432-c4d2e57edeb5}" xmlns:x15="x"><x15:workbookPr chartTrackingRefBase="1" other="2"/></ext>"#);
        assert_eq!(
            rebuild(&x15, WORKBOOK).as_deref(),
            Some(
                format!(
                    r#"<ext uri="{{140A7094-0E35-4892-8432-C4D2E57EDEB5}}" xmlns:x15="{NS_X15}"><x15:workbookPr chartTrackingRefBase="1"/></ext>"#
                )
                .as_str()
            )
        );
        // A known URI with unexpected content: children, text, another element, or nothing.
        for bad in [
            r#"<ext uri="{140A7094-0E35-4892-8432-C4D2E57EDEB5}"><x15:workbookPr><x:y/></x15:workbookPr></ext>"#,
            r#"<ext uri="{140A7094-0E35-4892-8432-C4D2E57EDEB5}"><x15:workbookPr>text</x15:workbookPr></ext>"#,
            r#"<ext uri="{140A7094-0E35-4892-8432-C4D2E57EDEB5}"><x15:other/></ext>"#,
            r#"<ext uri="{140A7094-0E35-4892-8432-C4D2E57EDEB5}"><x15:workbookPr/><x15:workbookPr/></ext>"#,
            r#"<ext uri="{140A7094-0E35-4892-8432-C4D2E57EDEB5}"/>"#,
        ] {
            assert_eq!(rebuild(&ext(bad), WORKBOOK), None, "{bad}");
        }
        // Not allowlisted: the data model and slicer caches point at other parts.
        for uri in ["{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}", "{BBE1A952-AA13-448e-AADC-164F8A28A991}", "GOOGLESHEETSCUSTOMDATAVERSION2"] {
            assert_eq!(rebuild(&ext(&format!(r#"<ext uri="{uri}"><x:workbookPr/></ext>"#)), WORKBOOK), None);
        }
        // Sheet entries are not workbook entries.
        let plv = ext(r#"<ext uri="{64002731-A6B0-56B0-2670-7721B7C09600}"><mx:PLV Mode="1" OnePage="0" WScale="0"/></ext>"#);
        assert_eq!(rebuild(&plv, WORKBOOK), None);
        assert!(rebuild(&plv, SHEET).unwrap().contains(r#"<mx:PLV Mode="1" OnePage="0" WScale="0"/>"#));
    }

    #[test]
    fn values_that_are_not_flags_or_numbers_are_left_out() {
        let e =
            ext(r#"<ext uri="{79F54976-1DA5-4618-B147-4CDE4B953A38}"><x14:workbookPr defaultImageDpi="&quot;&gt;&lt;x" accuracyVersion="1"/></ext>"#);
        assert_eq!(
            rebuild(&e, WORKBOOK).as_deref(),
            Some(
                format!(r#"<ext uri="{{79F54976-1DA5-4618-B147-4CDE4B953A38}}" xmlns:x14="{NS_X14}"><x14:workbookPr accuracyVersion="1"/></ext>"#)
                    .as_str()
            )
        );
    }

    #[test]
    fn written_uris_are_not_repeated() {
        let mut sheet = Sheet::new("A".to_string());
        let plv = rebuild(&ext(r#"<ext uri="{64002731-A6B0-56B0-2670-7721B7C09600}"><mx:PLV Mode="0"/></ext>"#), SHEET).unwrap();
        sheet.preserved = Some(Arc::new(Preserved { elements: vec![PreservedXml { slot: "ext".into(), xml: plv.clone() }], ..Default::default() }));
        assert_eq!(sheet_exts(&sheet, ""), plv);
        assert_eq!(sheet_exts(&sheet, r#"<ext uri="{64002731-a6b0-56b0-2670-7721b7c09600}">"#), "");
    }
}
