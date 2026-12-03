use std::collections::HashMap;
use std::fmt::Write as _;

use gridcraft_model::Style;
use gridcraft_model::preserved::{PreservedTableStyle, PreservedTableStyleElement, PreservedTableStyles};

use crate::styles::NumFmts;
use crate::xml::{El, esc_attr};

pub(super) fn read(root: &El, dxfs: &[Style], palette: &[u32]) -> Option<PreservedTableStyles> {
    let collection = root.child("tableStyles")?;
    let mut source_styles = collection.kids("tableStyle").filter(|style| style.attr("name").is_some_and(|name| !name.is_empty())).peekable();
    source_styles.peek()?;
    let source_dxfs: Vec<_> = root.child("dxfs").into_iter().flat_map(|node| node.kids("dxf")).collect();
    let mut kept = PreservedTableStyles {
        default_table: collection.attr("defaultTableStyle").map(str::to_owned),
        default_pivot: collection.attr("defaultPivotStyle").map(str::to_owned),
        ..Default::default()
    };
    let mut local_ids = HashMap::new();
    for source in source_styles {
        let mut style = PreservedTableStyle {
            name: source.attr("name").unwrap_or_default().to_owned(),
            table: source.attr_bool("table"),
            pivot: source.attr_bool("pivot"),
            elements: Vec::new(),
        };
        for element in source.kids("tableStyleElement") {
            let (Some(kind), Some(id)) = (element.attr("type"), element.attr_u32("dxfId")) else { continue };
            let (Some(dxf), Some(format)) = (source_dxfs.get(id as usize), dxfs.get(id as usize)) else { continue };
            let dxf = *local_ids.entry(id).or_insert_with(|| {
                let local = kept.dxfs.len();
                // Keep the XML: the cell rendering model approximates gradient fills, for example.
                let xml = crate::chart::to_craft_el(dxf).to_xml();
                let number_format = dxf.child("numFmt").map(|_| format.num_fmt.clone());
                kept.dxfs.push((xml, number_format));
                local
            });
            style.elements.push(PreservedTableStyleElement { kind: kind.to_owned(), size: element.attr_u32("size"), dxf });
        }
        kept.styles.push(style);
    }
    if kept.styles.is_empty() {
        return None;
    }
    if root.path(&["colors", "indexedColors"]).is_some() {
        kept.indexed_colors = palette.to_vec();
    }
    Some(kept)
}

/// Append these formats after all formats the sheet and pivot writers already assigned.
pub(super) fn write_dxfs(styles: &PreservedTableStyles, xml: &mut String, formats: &mut NumFmts) {
    for (dxf, number_format) in &styles.dxfs {
        if let Some(number_format) = number_format
            && let Ok(mut dxf) = craft_xml::parse(dxf.as_bytes())
            && let Some(num_fmt) = dxf.child_mut("numFmt")
        {
            let code = number_format.as_str();
            num_fmt.set_attr("numFmtId", formats.id(code));
            num_fmt.set_attr("formatCode", code);
            dxf.write_xml(xml);
        } else {
            xml.push_str(dxf);
        }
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
            let _ = write!(xml, "<tableStyleElement type=\"{}\" dxfId=\"{}\"", esc_attr(&element.kind), first_dxf + element.dxf);
            if let Some(size) = element.size {
                let _ = write!(xml, " size=\"{size}\"");
            }
            xml.push_str("/>");
        }
        xml.push_str("</tableStyle>");
    }
    xml.push_str("</tableStyles>");
    // Kept differential formats may still refer to their source palette by index.
    if !styles.indexed_colors.is_empty() {
        xml.push_str("<colors><indexedColors>");
        for color in &styles.indexed_colors {
            let _ = write!(xml, "<rgbColor rgb=\"FF{color:06X}\"/>");
        }
        xml.push_str("</indexedColors></colors>");
    }
}
