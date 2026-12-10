//! Excel 2010 (x14) conditional-format rules kept as the file wrote them: the reader's [`El`] drops
//! namespace prefixes, so writing one back names its elements from the schema's own table (x14:*,
//! and `f` is xm:f). Settings the model does not hold (a bar's border, axis, negative colours,
//! lengths; custom icon picks) thus survive a save unchanged.

use std::fmt::Write as _;

use crate::xml::El;

/// Elements of MS-XLSX 2.4.6 `CT_CfRule` and `CT_DataBar`/`CT_IconSet` in the x14 namespace; `f` is
/// the one child the schema puts in `xm`.
const X14: &[&str] = &[
    "cfRule",
    "dataBar",
    "iconSet",
    "cfvo",
    "cfIcon",
    "color",
    "fillColor",
    "borderColor",
    "negativeFillColor",
    "negativeBorderColor",
    "axisColor",
];

pub(crate) fn element_xml(el: &El) -> String {
    let mut s = String::new();
    write_el(el, &mut s);
    s
}

fn write_el(el: &El, out: &mut String) {
    let name = if X14.contains(&el.name.as_str()) {
        format!("x14:{}", el.name)
    } else if el.name == "f" {
        "xm:f".to_string()
    } else {
        // not expected inside a kept rule; kept verbatim in name so nothing is invented
        el.name.clone()
    };
    let _ = write!(out, "<{name}");
    for (k, v) in &el.attrs {
        let _ = write!(out, " {k}=\"{}\"", crate::xml::esc_attr(v));
    }
    if el.children.is_empty() && el.text.is_empty() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    out.push_str(&crate::xml::esc(&el.text));
    for c in &el.children {
        write_el(c, out);
    }
    let _ = write!(out, "</{name}>");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_its_elements_from_the_schema_and_keeps_every_attribute_and_the_text() {
        let el = crate::xml::parse(
            br#"<cfRule type="dataBar" id="{A}"><dataBar border="1" minLength="5"><cfvo type="num"><f>1</f></cfvo><borderColor rgb="FF0000"/></dataBar></cfRule>"#,
        )
        .unwrap();
        let x = element_xml(&el);
        assert!(x.starts_with(r#"<x14:cfRule type="dataBar" id="{A}">"#), "{x}");
        assert!(x.contains(r#"<x14:dataBar border="1" minLength="5">"#), "{x}");
        assert!(x.contains("<x14:cfvo type=\"num\"><xm:f>1</xm:f></x14:cfvo>"), "{x}");
        assert!(x.contains(r#"<x14:borderColor rgb="FF0000"/>"#), "{x}");
    }
}
