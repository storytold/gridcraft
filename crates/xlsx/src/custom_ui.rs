//! The workbook's ribbon part (`customUI/customUI14.xml`, Office 2010 namespace, or the Office
//! 2007 `customUI/customUI.xml`), from the published RibbonX schema.
//!
//! [`parse_exact`] models a ribbon only when the model can write all of it back (tabs, groups,
//! macro buttons); anything richer stays in the file as kept content, and [`parse_buttons`] still
//! finds its macro buttons so they show and run.

use std::fmt::Write as _;

use gridcraft_model::ribbon::MAX_RIBBON_ITEMS;
use gridcraft_model::{Ribbon, RibbonButton, RibbonGroup, RibbonTab};

use crate::xml::{self, El, esc_attr};

pub const NS_CUSTOM_UI14: &str = "http://schemas.microsoft.com/office/2009/07/customui";
pub const REL_CUSTOM_UI14: &str = "http://schemas.microsoft.com/office/2007/relationships/ui/extensibility";
pub const PART_CUSTOM_UI14: &str = "customUI/customUI14.xml";

/// Whether the part is the Office 2010 flavour (preferred when a file holds both).
pub fn is_v14(bytes: &[u8]) -> bool {
    // Read the root element's namespace declarations with the XML parser: a prefixed
    // declaration, single quotes or whitespace around `=` all mean the same thing, while the
    // URI inside a button attribute must not select the part.
    let bytes = xml::to_utf8(bytes);
    let mut reader = quick_xml::Reader::from_reader(bytes.as_ref());
    let mut buf = Vec::new();
    while let Ok(event) = reader.read_event_into(&mut buf) {
        match event {
            quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e) => {
                if e.local_name().as_ref() != "customUI" {
                    return false;
                }
                let prefix = e.name().prefix();
                let want = match prefix {
                    Some(p) => format!("xmlns:{}", p.as_ref()),
                    None => "xmlns".to_string(),
                };
                return e.attributes().flatten().any(|a| {
                    a.key.as_ref() == want
                        && a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map(|v| v.trim().to_string()).unwrap_or_default() == NS_CUSTOM_UI14
                });
            }
            quick_xml::events::Event::Eof => return false,
            _ => {}
        }
        buf.clear();
    }
    false
}

fn only(e: &El, allowed: &[&str]) -> bool {
    e.text.trim().is_empty() && e.attrs.iter().all(|(k, v)| allowed.contains(&k.as_str()) || (k == "startFromScratch" && v == "false"))
}

/// The ribbon, when it is made only of what the model holds; `None` otherwise (or when it isn't
/// a ribbon part at all).
pub fn parse_exact(bytes: &[u8]) -> Option<Ribbon> {
    let root = xml::parse(bytes).ok()?;
    if root.name != "customUI" || !only(&root, &[]) {
        return None;
    }
    let mut out = Ribbon::default();
    for ribbon in &root.children {
        if ribbon.name != "ribbon" || !only(ribbon, &[]) {
            return None;
        }
        for tabs in &ribbon.children {
            if tabs.name != "tabs" || !only(tabs, &[]) {
                return None;
            }
            for tab in &tabs.children {
                if tab.name != "tab" || !only(tab, &["id", "idMso", "label"]) || tab.children.len() > MAX_RIBBON_ITEMS {
                    return None;
                }
                let builtin = tab.attr("idMso").map(str::to_string);
                let id = tab.attr("id").unwrap_or("").to_string();
                if builtin.is_some() == !id.is_empty() {
                    return None;
                }
                let mut t = RibbonTab { id, builtin, label: tab.attr("label").unwrap_or("").to_string(), groups: Vec::new() };
                for group in &tab.children {
                    if group.name != "group" || !only(group, &["id", "label"]) || group.children.len() > MAX_RIBBON_ITEMS {
                        return None;
                    }
                    let mut g =
                        RibbonGroup { id: group.attr("id")?.to_string(), label: group.attr("label").unwrap_or("").to_string(), buttons: Vec::new() };
                    for b in &group.children {
                        let allowed = ["id", "label", "onAction", "imageMso", "size", "screentip", "supertip", "tag"];
                        if b.name != "button" || !only(b, &allowed) || !b.children.is_empty() {
                            return None;
                        }
                        let large = match b.attr("size") {
                            None | Some("normal") => false,
                            Some("large") => true,
                            Some(_) => return None,
                        };
                        g.buttons.push(button(b, b.attr("id")?, large)?);
                    }
                    t.groups.push(g);
                }
                out.tabs.push(t);
            }
        }
    }
    (out.tabs.len() <= MAX_RIBBON_ITEMS).then_some(out)
}

fn button(b: &El, id: &str, large: bool) -> Option<RibbonButton> {
    let s = |k: &str| b.attr(k).map(str::to_string);
    Some(RibbonButton {
        id: id.to_string(),
        label: s("label").unwrap_or_default(),
        on_action: s("onAction")?,
        image: s("imageMso"),
        large,
        screentip: s("screentip"),
        supertip: s("supertip"),
        tag: s("tag"),
        plugin: None,
    })
}

/// The macro buttons of any ribbon part, wherever they sit in a group (menus and split buttons
/// included), for showing a ribbon that isn't modelled. Buttons without a fixed label are named
/// by their id; built-in commands (`idMso`) and buttons without `onAction` are left out.
/// Namespace bindings in scope for `el` (its own declarations override inherited prefixes).
fn scoped(base: &[(String, String)], el: &El) -> Vec<(String, String)> {
    let mut v = base.to_vec();
    for (p, u) in &el.namespaces {
        if let Some(slot) = v.iter_mut().find(|(k, _)| k == p) {
            slot.1 = u.clone();
        } else {
            v.push((p.clone(), u.clone()));
        }
    }
    v
}

/// The control's identity for dispatch: `id` as written, or an `idQ` QName expanded with the
/// namespace URI bound to its prefix (so two local prefixes bound to different URIs stay distinct).
fn control_id(el: &El, ns: &[(String, String)]) -> String {
    if let Some(id) = el.attr("id") {
        return id.to_string();
    }
    let Some(idq) = el.attr("idQ") else { return String::new() };
    let (prefix, local) = idq.split_once(':').map_or(("", idq), |(p, l)| (p, l));
    match ns.iter().rev().find(|(k, _)| k == prefix) {
        Some((_, uri)) => format!("{{{uri}}}{local}"),
        None => idq.to_string(),
    }
}

/// The raw control id (for a fallback label), without expansion.
fn display_id(el: &El) -> String {
    el.attr("id").or(el.attr("idQ")).unwrap_or("").to_string()
}

pub fn parse_buttons(bytes: &[u8]) -> Ribbon {
    let mut out = Ribbon::default();
    let Ok(root) = xml::parse(bytes) else { return out };
    let root_ns = scoped(&[], &root);
    let ribbon_ns = root.path(&["ribbon"]).map(|r| scoped(&root_ns, r)).unwrap_or_else(|| root_ns.clone());
    let tabs_el = root.path(&["ribbon", "tabs"]);
    let tabs_ns = tabs_el.map(|t| scoped(&ribbon_ns, t)).unwrap_or_else(|| ribbon_ns.clone());
    let tabs = tabs_el.map(|t| t.children.as_slice()).unwrap_or(&[]);
    for tab in tabs.iter().filter(|t| t.name == "tab").take(MAX_RIBBON_ITEMS) {
        if tab.flag("visible", true) {
            let tab_ns = scoped(&tabs_ns, tab);
            let mut t = RibbonTab {
                id: control_id(tab, &tab_ns),
                builtin: tab.attr("idMso").map(str::to_string),
                label: tab.attr("label").unwrap_or("").to_string(),
                groups: Vec::new(),
            };
            for group in tab.kids("group").filter(|g| g.flag("visible", true)).take(MAX_RIBBON_ITEMS) {
                let group_ns = scoped(&tab_ns, group);
                let mut g =
                    RibbonGroup { id: control_id(group, &group_ns), label: group.attr("label").unwrap_or("").to_string(), buttons: Vec::new() };
                collect(group, &mut g.buttons, 0, &group_ns);
                if !g.buttons.is_empty() {
                    t.groups.push(g);
                }
            }
            if !t.groups.is_empty() {
                out.tabs.push(t);
            }
        }
    }
    out
}

fn collect(e: &El, out: &mut Vec<RibbonButton>, depth: usize, ns: &[(String, String)]) {
    if depth > 8 {
        return;
    }
    for c in &e.children {
        if out.len() >= MAX_RIBBON_ITEMS {
            return;
        }
        let here = scoped(ns, c);
        if c.name == "button" && c.attr("idMso").is_none() && c.flag("visible", true) && c.flag("enabled", true) {
            let large = c.attr("size") == Some("large");
            let id = control_id(c, &here);
            if let Some(mut b) = button(c, &id, large) {
                if b.label.is_empty() {
                    b.label = display_id(c);
                }
                out.push(b);
            }
        } else if c.flag("visible", true) && c.flag("enabled", true) {
            collect(c, out, depth + 1, &here);
        }
    }
}

/// GridCraft's own ribbon metadata: each button id mapped to the macro add-in it runs.
pub fn write_plugins(r: &Ribbon) -> Option<Vec<u8>> {
    let mut plugins = serde_json::Map::new();
    for b in r.tabs.iter().flat_map(|t| &t.groups).flat_map(|g| &g.buttons) {
        if let Some(p) = &b.plugin {
            plugins.insert(b.id.clone(), serde_json::Value::String(p.clone()));
        }
    }
    (!plugins.is_empty()).then(|| serde_json::json!({"plugins": plugins}).to_string().into_bytes())
}

/// Applies GridCraft's ribbon metadata to the parsed buttons (matched by id).
pub fn apply_plugins(bytes: &[u8], r: &mut Ribbon) {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else { return };
    let Some(plugins) = v.get("plugins").and_then(serde_json::Value::as_object) else { return };
    for b in r.tabs.iter_mut().flat_map(|t| &mut t.groups).flat_map(|g| &mut g.buttons) {
        if let Some(p) = plugins.get(&b.id).and_then(serde_json::Value::as_str).filter(|p| !p.is_empty()) {
            b.plugin = Some(p.to_string());
        }
    }
}

/// The ribbon as a `customUI14.xml` part.
pub fn write(r: &Ribbon) -> String {
    let mut x = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<customUI xmlns=\"{NS_CUSTOM_UI14}\"><ribbon><tabs>");
    for t in &r.tabs {
        match &t.builtin {
            Some(mso) => {
                let _ = write!(x, "<tab idMso=\"{}\"", esc_attr(mso));
            }
            None => {
                let _ = write!(x, "<tab id=\"{}\"", esc_attr(&t.id));
            }
        }
        if !t.label.is_empty() {
            let _ = write!(x, " label=\"{}\"", esc_attr(&t.label));
        }
        x.push('>');
        for g in &t.groups {
            let _ = write!(x, "<group id=\"{}\" label=\"{}\">", esc_attr(&g.id), esc_attr(&g.label));
            for b in &g.buttons {
                let _ = write!(x, "<button id=\"{}\" label=\"{}\"", esc_attr(&b.id), esc_attr(&b.label));
                if b.large {
                    x.push_str(" size=\"large\"");
                }
                for (k, v) in [("imageMso", &b.image), ("screentip", &b.screentip), ("supertip", &b.supertip), ("tag", &b.tag)] {
                    if let Some(v) = v {
                        let _ = write!(x, " {k}=\"{}\"", esc_attr(v));
                    }
                }
                let _ = write!(x, " onAction=\"{}\"/>", esc_attr(&b.on_action));
            }
            x.push_str("</group>");
        }
        x.push_str("</tab>");
    }
    x.push_str("</tabs></ribbon></customUI>");
    x
}

#[cfg(test)]
mod namespace_tests {
    use super::*;

    #[test]
    fn the_2010_namespace_is_read_from_the_root_element() {
        let xml = br#"<?xml version="1.0"?><customUI xmlns='http://schemas.microsoft.com/office/2009/07/customui'><ribbon/></customUI>"#;
        assert!(is_v14(xml));
        let prefixed = br#"<x:customUI xmlns:x = "http://schemas.microsoft.com/office/2009/07/customui"><x:ribbon/></x:customUI>"#;
        assert!(is_v14(prefixed));
        let attribute_only = br#"<customUI xmlns="http://schemas.microsoft.com/office/2007/relationships/ui/extensibility"><button tag="http://schemas.microsoft.com/office/2009/07/customui"/></customUI>"#;
        assert!(!is_v14(attribute_only));
    }
}

#[cfg(test)]
mod idq_namespace_tests {
    use super::*;

    #[test]
    fn idq_controls_with_different_namespace_bindings_stay_distinct() {
        let xml = br#"<customUI xmlns="http://schemas.microsoft.com/office/2009/07/customui"><ribbon><tabs><tab id="t" label="T">
            <group id="g" label="G">
                <button xmlns:x="urn:one" idQ="x:run" label="One" onAction="Macro1"/>
                <button xmlns:x="urn:two" idQ="x:run" label="Two" onAction="Macro2"/>
            </group></tab></tabs></ribbon></customUI>"#;
        let ribbon = parse_buttons(xml);
        let buttons: Vec<&RibbonButton> = ribbon.tabs.iter().flat_map(|t| &t.groups).flat_map(|g| &g.buttons).collect();
        assert_eq!(buttons.len(), 2);
        assert_eq!(buttons[0].id, "{urn:one}run");
        assert_eq!(buttons[1].id, "{urn:two}run");
        assert_eq!((buttons[0].label.as_str(), buttons[1].label.as_str()), ("One", "Two"));
        assert_eq!((buttons[0].on_action.as_str(), buttons[1].on_action.as_str()), ("Macro1", "Macro2"));
        // Declarations on the skipped ribbon/tabs ancestors are inherited (tabs overrides ribbon).
        let nested = br#"<customUI xmlns="http://schemas.microsoft.com/office/2009/07/customui"><ribbon xmlns:x="urn:outer"><tabs xmlns:x="urn:inner"><tab id="t" label="T"><group id="g" label="G"><button idQ="x:run" label="N" onAction="M"/></group></tab></tabs></ribbon></customUI>"#;
        let b = &parse_buttons(nested).tabs[0].groups[0].buttons[0];
        assert_eq!(b.id, "{urn:inner}run", "nearest ancestor namespace wins");
    }
}
