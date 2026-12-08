//! Opaque native-project extensions carried in a custom XML part, not worksheet cells.
use crate::{IoError, xml};
use gridcraft_model::{
    Workbook,
    preserved::{Preserved, PreservedPart, PreservedRel},
};
use std::collections::BTreeMap;
use std::sync::Arc;

const CONTENT_TYPE: &str = "application/vnd.craft.project-data+xml";
const PART: &str = "customXml/craft-project-data.xml";
const LIMIT: usize = 32 * 1024 * 1024;

pub(crate) fn read(wb: &mut Workbook) -> Result<(), IoError> {
    let Some(parts) = &wb.preserved else {
        return Ok(());
    };
    let matching: Vec<_> = parts.parts.iter().filter(|p| p.content_type == CONTENT_TYPE).collect();
    if matching.len() > 1 {
        return Err(IoError::Format("duplicate project extension parts".into()));
    }
    if let Some(part) = matching.first() {
        if part.data.len() > LIMIT {
            return Err(IoError::TooLarge("project extensions".into()));
        }
        let root = xml::parse(&part.data)?;
        if root.name != "projectData" {
            return Err(IoError::Format("invalid project extension root".into()));
        }
        wb.extensions = serde_json::from_str::<BTreeMap<String, Arc<serde_json::Value>>>(&root.text)
            .map_err(|e| IoError::Format(format!("project extensions: {e}")))?;
    }
    Ok(())
}

pub(crate) fn prepare(wb: &Workbook) -> Result<Option<Workbook>, IoError> {
    let old = wb.preserved.as_ref().is_some_and(|p| p.parts.iter().any(|p| p.content_type == CONTENT_TYPE));
    if !old && wb.extensions.is_empty() {
        return Ok(None);
    }
    let mut copy = wb.clone();
    let data = copy.preserved.get_or_insert_with(|| Arc::new(Preserved::default()));
    let data = Arc::make_mut(data);
    let removed: Vec<_> = data.parts.iter().filter(|p| p.content_type == CONTENT_TYPE).map(|p| p.name.clone()).collect();
    data.parts.retain(|p| p.content_type != CONTENT_TYPE);
    data.rels.retain(|r| !removed.contains(&r.target));
    data.package_rels.retain(|r| !removed.contains(&r.target));
    if !copy.extensions.is_empty() {
        let json = serde_json::to_string(&copy.extensions).map_err(|e| IoError::Format(e.to_string()))?;
        let text = format!("<projectData xmlns=\"urn:craft:project-data:1\">{}</projectData>", xml::esc(&json));
        if text.len() > LIMIT {
            return Err(IoError::TooLarge("project extensions".into()));
        }
        if data.parts.iter().any(|p| p.name.eq_ignore_ascii_case(PART)) {
            return Err(IoError::Format("project extension part name is already in use".into()));
        }
        data.parts.push(PreservedPart {
            name: PART.into(),
            content_type: CONTENT_TYPE.into(),
            data: Arc::from(text.into_bytes()),
            ..Default::default()
        });
        data.rels.push(PreservedRel {
            id: "craftProjectData".into(),
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml".into(),
            target: PART.into(),
            external: false,
        });
    }
    Ok(Some(copy))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_metadata_round_trips_and_can_be_deleted_without_touching_cells() {
        let mut wb = Workbook::new();
        let data = Arc::new(serde_json::json!({"version":1,"draft":"<draft> & Unicode λ"}));
        wb.extensions.insert("test.conversations".into(), data.clone());
        let encoded = crate::write_xlsx(&wb).unwrap();
        let (mut back, _) = crate::read_xlsx(&encoded).unwrap();
        assert_eq!(back.extensions.get("test.conversations"), Some(&data));
        assert_eq!(back.active().unwrap().cells.len(), wb.active().unwrap().cells.len());
        back.extensions.clear();
        let (removed, _) = crate::read_xlsx(&crate::write_xlsx(&back).unwrap()).unwrap();
        assert!(removed.extensions.is_empty());
        assert!(!removed.preserved.as_ref().is_some_and(|p| p.parts.iter().any(|p| p.content_type == CONTENT_TYPE)));
    }
}
