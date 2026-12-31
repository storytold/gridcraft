use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use craft_xlsx::ns::{MAIN, MAIN_STRICT};
use craft_xml::{El, Node};
use gridcraft_model::NumFmt;
use gridcraft_model::preserved::{PreservedTableStyle, PreservedTableStyleElement, PreservedTableStyles};

use crate::styles::NumFmts;
use crate::tables::{INDEXED, builtin_format, is_locale_format};
use crate::xml::esc_attr;

fn namespace<'a>(element: &'a El, prefix: &str) -> Option<&'a str> {
    element.ns_decls().find_map(|(key, uri)| (key == prefix).then_some(uri))
}

fn spreadsheet_name<'a>(element: &El, local: &str, inherited: impl FnOnce(&str) -> Option<&'a str>) -> bool {
    if element.local() != local {
        return false;
    }
    let prefix = element.prefix();
    matches!(namespace(element, prefix).or_else(|| inherited(prefix)), Some(MAIN | MAIN_STRICT))
}

fn output_namespace(uri: &str) -> &str {
    if uri == MAIN_STRICT { MAIN } else { uri }
}

// GridCraft writes Transitional SpreadsheetML. Preserve the names and foreign bindings.
fn normalize_dxf_namespaces(element: &mut El) {
    for (name, uri) in &mut element.attrs {
        if uri == MAIN_STRICT && (name == "xmlns" || name.starts_with("xmlns:")) {
            MAIN.clone_into(uri);
        }
    }
    for child in element.elements_mut() {
        normalize_dxf_namespaces(child);
    }
}

pub(super) fn read(bytes: &[u8], palette: &[u32]) -> Result<Option<PreservedTableStyles>, craft_xml::Error> {
    // The ordinary style reader strips prefixes. Preserve qualified names and declarations here.
    let root = craft_xml::parse(bytes)?;
    let root_ns = |prefix: &str| namespace(&root, prefix);
    let Some(collection) = root.elements().find(|e| spreadsheet_name(e, "tableStyles", root_ns)) else { return Ok(None) };
    let collection_ns = |prefix: &str| namespace(collection, prefix).or_else(|| root_ns(prefix));
    let dxfs = root.elements().find(|e| spreadsheet_name(e, "dxfs", root_ns));
    let dxf_ns = |prefix: &str| dxfs.and_then(|e| namespace(e, prefix)).or_else(|| root_ns(prefix));
    let source_dxfs: Vec<_> = dxfs.into_iter().flat_map(El::elements).filter(|e| spreadsheet_name(e, "dxf", dxf_ns)).collect();
    let custom_formats: HashMap<_, _> = root
        .elements()
        .find(|e| spreadsheet_name(e, "numFmts", root_ns))
        .into_iter()
        .flat_map(|list| list.elements().filter(move |e| spreadsheet_name(e, "numFmt", |p| namespace(list, p).or_else(|| root_ns(p)))))
        .filter_map(|e| Some((e.attr_u32("numFmtId")?, e.attr("formatCode")?)))
        .collect();

    let mut kept = PreservedTableStyles {
        default_table: collection.attr("defaultTableStyle").map(str::to_owned),
        default_pivot: collection.attr("defaultPivotStyle").map(str::to_owned),
        ..Default::default()
    };
    let mut local_ids = HashMap::new();
    let mut codes = HashMap::new();
    for source in collection.elements().filter(|e| spreadsheet_name(e, "tableStyle", collection_ns)) {
        let Some(name) = source.attr("name").filter(|name| !name.is_empty()) else { continue };
        let style_ns = |prefix: &str| namespace(source, prefix).or_else(|| collection_ns(prefix));
        let mut style =
            PreservedTableStyle { name: name.to_owned(), table: source.attr_bool("table"), pivot: source.attr_bool("pivot"), elements: Vec::new() };
        for element in source.elements().filter(|e| spreadsheet_name(e, "tableStyleElement", style_ns)) {
            let Some(kind) = element.attr("type") else { continue };
            let dxf = match element.attr("dxfId") {
                None => None,
                Some(id) => {
                    let Some(id) = craft_xml::value::to_u32(id) else { continue };
                    let Some(dxf) = source_dxfs.get(id as usize) else { continue };
                    Some(*local_ids.entry(id).or_insert_with(|| {
                        let num_fmt = dxf.elements().find(|e| spreadsheet_name(e, "numFmt", |p| namespace(dxf, p).or_else(|| dxf_ns(p))));
                        let number_format = num_fmt.and_then(|e| {
                            let id = e.attr_u32("numFmtId");
                            let code =
                                e.attr("formatCode").or_else(|| id.and_then(|id| custom_formats.get(&id).copied().or_else(|| builtin_format(id))));
                            // The reader's locale gives this id its code: the fragment keeps it as it is.
                            if code.is_none() && id.is_some_and(is_locale_format) {
                                return None;
                            }
                            let code = code.unwrap_or("General");
                            let format = codes.entry(code).or_insert_with(|| NumFmt::new(code)).clone();
                            Some(match id {
                                // An id the file declares itself is a custom format.
                                Some(id) if !custom_formats.contains_key(&id) => format.with_xlsx_builtin_id(id),
                                _ => format,
                            })
                        });
                        // The new list has SpreadsheetML as its default. Keep a different source default on this fragment.
                        let mut fragment = (*dxf).clone();
                        normalize_dxf_namespaces(&mut fragment);
                        let default_ns = output_namespace(dxf_ns("").unwrap_or_default());
                        if default_ns != MAIN && namespace(&fragment, "").is_none() {
                            fragment.set_attr("xmlns", default_ns);
                        }
                        let local = kept.dxfs.len();
                        kept.dxfs.push((fragment.to_xml(), number_format));
                        local
                    }))
                }
            };
            style.elements.push(PreservedTableStyleElement { kind: kind.to_owned(), size: element.attr_u32("size"), dxf });
        }
        kept.styles.push(style);
    }
    if kept.styles.is_empty() {
        return Ok(None);
    }
    if !kept.dxfs.is_empty() {
        // Keep shared ancestor bindings on the list and any local overrides on the fragments.
        let inherited: BTreeMap<_, _> = root.ns_decls().chain(dxfs.into_iter().flat_map(El::ns_decls)).collect();
        kept.dxf_namespaces = inherited
            .into_iter()
            .filter(|(prefix, _)| !prefix.is_empty())
            .map(|(prefix, uri)| (prefix.to_owned(), output_namespace(uri).to_owned()))
            .collect();
    }
    if root.path(&[craft_xml::Local("colors"), craft_xml::Local("indexedColors")]).is_some() {
        kept.indexed_colors = palette.to_vec();
    }
    Ok(Some(kept))
}

/// Append these formats after all formats the sheet and pivot writers already assigned.
pub(super) fn write_dxfs(styles: &PreservedTableStyles, xml: &mut String, formats: &mut NumFmts) {
    let list_ns = |prefix: &str| {
        if prefix.is_empty() {
            return Some(MAIN);
        }
        styles.dxf_namespaces.iter().find_map(|(key, uri)| (key == prefix).then_some(uri.as_str()))
    };
    for (source, number_format) in &styles.dxfs {
        if let Some(number_format) = number_format
            && let Ok(mut dxf) = craft_xml::parse(source.as_bytes())
        {
            let position = dxf
                .children
                .iter()
                .position(|node| matches!(node, Node::El(e) if spreadsheet_name(e, "numFmt", |p| namespace(&dxf, p).or_else(|| list_ns(p)))));
            if let Some(Node::El(num_fmt)) = position.and_then(|i| dxf.children.get_mut(i)) {
                num_fmt.set_attr("numFmtId", formats.format_id(number_format));
                num_fmt.set_attr("formatCode", number_format.as_str());
                dxf.write_xml(xml);
                continue;
            }
        }
        xml.push_str(source);
    }
}

fn attr(xml: &mut String, name: &str, value: Option<&str>) {
    if let Some(value) = value {
        let _ = write!(xml, " {name}=\"{}\"", esc_attr(value));
    }
}

pub(super) fn write(styles: &PreservedTableStyles, first_dxf: usize, xml: &mut String) {
    let _ = write!(xml, "<tableStyles count=\"{}\"", styles.styles.len());
    attr(xml, "defaultTableStyle", styles.default_table.as_deref());
    attr(xml, "defaultPivotStyle", styles.default_pivot.as_deref());
    xml.push('>');
    for style in &styles.styles {
        let _ = write!(xml, "<tableStyle name=\"{}\" count=\"{}\"", esc_attr(&style.name), style.elements.len());
        for (name, flag) in [("table", style.table), ("pivot", style.pivot)] {
            if let Some(flag) = flag {
                let _ = write!(xml, " {name}=\"{}\"", u8::from(flag));
            }
        }
        xml.push('>');
        for element in &style.elements {
            let _ = write!(xml, "<tableStyleElement type=\"{}\"", esc_attr(&element.kind));
            if let Some(dxf) = element.dxf {
                let _ = write!(xml, " dxfId=\"{}\"", first_dxf + dxf);
            }
            if let Some(size) = element.size {
                let _ = write!(xml, " size=\"{size}\"");
            }
            xml.push_str("/>");
        }
        xml.push_str("</tableStyle>");
    }
    xml.push_str("</tableStyles>");
    // Kept differential formats may still refer to their source palette by index. The indices after
    // the palette are system colours: a longer source list would give automatic cell colours, written
    // as index 64, a fixed colour.
    if !styles.indexed_colors.is_empty() {
        xml.push_str("<colors><indexedColors>");
        for color in styles.indexed_colors.iter().take(INDEXED.len()) {
            let _ = write!(xml, "<rgbColor rgb=\"FF{color:06X}\"/>");
        }
        xml.push_str("</indexedColors></colors>");
    }
}
