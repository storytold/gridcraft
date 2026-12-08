//! Native persistence of the standard custom-properties leaf part. Other package graphs stay
//! with pass-through; they are never flattened into one XML blob.

use std::sync::Arc;

use gridcraft_model::custom_properties::MAX_CUSTOM_PROPERTIES_BYTES;
use gridcraft_model::{CustomProperties, Workbook};

use crate::IoError;
use crate::package::normalize;
use crate::write::{Out, Rels};

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties";
pub(super) const CONTENT_TYPE: &str = "application/vnd.openxmlformats-officedocument.custom-properties+xml";
const PART: &str = "docProps/custom.xml";

fn valid_xml(data: &[u8]) -> bool {
    // The shared adapter intentionally repairs malformed UTF-16. Original-byte emission
    // requires those bytes to be valid too, including its BOM-less UTF-16 forms.
    if data.len() > MAX_CUSTOM_PROPERTIES_BYTES {
        return false;
    }
    let utf16 = match data {
        [0xFF, 0xFE, body @ ..] => Some((true, body)),
        [0xFE, 0xFF, body @ ..] => Some((false, body)),
        [a, 0, b, 0, ..] if *a != 0 && *b != 0 => Some((true, data)),
        [0, a, 0, b, ..] if *a != 0 && *b != 0 => Some((false, data)),
        _ => None,
    };
    if let Some((little_endian, body)) = utf16 {
        let (pairs, trailing) = body.as_chunks::<2>();
        let units = pairs.iter().map(|pair| if little_endian { u16::from_le_bytes(*pair) } else { u16::from_be_bytes(*pair) });
        if !trailing.is_empty() || char::decode_utf16(units).any(|c| c.is_err()) {
            return false;
        }
    }
    const NAMES: craft_xml::Canonical<'static> =
        craft_xml::Canonical::new(&[("custom", "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties")]);
    let options = craft_xml::Options {
        doctype: craft_xml::Doctype::Reject,
        ..craft_xml::Options::canonical(&NAMES).strict().with_limits(craft_xml::Limits {
            max_input: MAX_CUSTOM_PROPERTIES_BYTES,
            max_depth: crate::xml::MAX_DEPTH,
            max_elements: crate::xml::MAX_XML_NODES,
            ..Default::default()
        })
    };
    options.parse(data).is_ok_and(|root| root.name == "custom:Properties")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PropertyRoots {
    Unknown,
    IncompleteWithEvidence,
    Complete(usize),
}

/// Evidence gathered while reading the original package; retained relationships alone have
/// already lost malformed records and cannot establish that a property part was a leaf.
pub struct SourceProperties {
    pub roots: PropertyRoots,
    pub leaf: bool,
}

/// ECMA-376 Part 1, Custom File Properties Part: at most one internal part, with no outgoing
/// relationships to standard parts. Only complete leaves can be promoted to native data.
pub fn promote(wb: &mut Workbook, source: SourceProperties) {
    // Only evidence of custom properties can block native save. Record that refusal before
    // inspecting storage: missing attributes, parts or dependencies can leave no graph at all.
    if matches!(source.roots, PropertyRoots::Unknown | PropertyRoots::Complete(0)) {
        return;
    }
    wb.props.custom_properties = Some(CustomProperties::XlsxOnly);
    if source.roots != PropertyRoots::Complete(1) || !source.leaf {
        return;
    }
    let Some(p) = wb.preserved.as_deref() else { return };
    let roots: Vec<_> = p.package_rels.iter().filter(|r| crate::passthrough::is_kind(r, &["custom-properties"])).collect();
    if roots.is_empty() {
        return;
    }
    let [root] = roots.as_slice() else { return };
    if root.external || root.rel_type != REL || p.package_rels.iter().filter(|r| r.id == root.id).count() != 1 {
        return;
    }
    let target = normalize(&root.target);
    let parts: Vec<_> = p.parts.iter().enumerate().filter(|(_, q)| normalize(&q.name) == target).collect();
    let [(index, part)] = parts.as_slice() else { return };
    if part.content_type != CONTENT_TYPE || !part.rels.is_empty() || part.data.len() > MAX_CUSTOM_PROPERTIES_BYTES || !valid_xml(&part.data) {
        return;
    }
    // Removing the leaf must not strand another owner. Includes sheet-owned pass-through graphs.
    let other_root =
        p.package_rels.iter().any(|r| !crate::passthrough::is_kind(r, &["custom-properties"]) && !r.external && normalize(&r.target) == target);
    let owners = std::iter::once(p).chain(wb.sheets.iter().filter_map(|s| s.preserved.as_deref()));
    if other_root
        || owners
            .flat_map(|q| {
                let parts = q.parts.iter().chain(q.vml.iter()).chain(q.charts.iter().flat_map(|chart| &chart.parts));
                q.rels.iter().chain(parts.flat_map(|part| &part.rels))
            })
            .any(|r| !r.external && normalize(&r.target) == target)
    {
        return;
    }
    let data = part.data.clone();
    let index = *index;
    let id = root.id.clone();
    let Some(p) = wb.preserved.as_mut() else { return };
    let p = Arc::make_mut(p);
    p.parts.remove(index);
    p.package_rels.retain(|r| r.id != id);
    wb.props.custom_properties = Some(CustomProperties::Xml(data));
}

/// Validate the native trust boundary and reserve the sole output name before pass-through parts
/// get theirs. Native data carries neither package paths nor relationships.
pub fn prepare_write(wb: &Workbook, out: &mut Out) -> Result<(), IoError> {
    if let Some(CustomProperties::Xml(data)) = &wb.props.custom_properties {
        if data.len() > MAX_CUSTOM_PROPERTIES_BYTES {
            return Err(IoError::TooLarge("custom document properties exceed 64 MiB".into()));
        }
        if !valid_xml(data) {
            return Err(IoError::Format("custom document properties are not a Properties XML part".into()));
        }
        if wb.preserved.as_deref().is_some_and(|p| p.package_rels.iter().any(|r| crate::passthrough::is_kind(r, &["custom-properties"]))) {
            return Err(IoError::Format("custom document properties have two write owners".into()));
        }
        out.kept.reserve(PART);
    }
    Ok(())
}

/// Called by the one package-root relationship writer, for both direct and native workbooks.
pub fn write(wb: &Workbook, root: &mut Rels, out: &mut Out) {
    if let Some(CustomProperties::Xml(data)) = &wb.props.custom_properties {
        root.add_raw(REL, PART, false);
        out.part(PART, Some(CONTENT_TYPE), data.to_vec());
    }
}
