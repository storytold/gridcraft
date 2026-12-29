//! Native JSON retains only the workbook's chart-sheet graph, not all opaque XLSX content.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use serde::de::{Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{
    MAX_PRESERVED_BYTES, MAX_PRESERVED_CHAIN as MAX_CHAIN, MAX_PRESERVED_PART_BYTES, MAX_PRESERVED_PARTS, MAX_PRESERVED_RELS as MAX_RELS, Preserved,
    PreservedPart, PreservedRel, PreservedSheet,
};

const TRANSITIONAL_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
const STRICT_REL: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships/";
const CHART_SHEET_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml";

// Fields a newer version adds are ignored, as in the rest of the model.
#[derive(Serialize, Deserialize)]
struct ChartSheets {
    #[serde(deserialize_with = "bounded::<_, _, MAX_PRESERVED_PARTS>")]
    sheets: Vec<PreservedSheet>,
    #[serde(deserialize_with = "bounded::<_, _, MAX_RELS>")]
    rels: Vec<PreservedRel>,
    #[serde(deserialize_with = "parts")]
    parts: Vec<Part>,
}

#[derive(Serialize, Deserialize)]
struct Part {
    name: String,
    content_type: String,
    #[serde(serialize_with = "data_write", deserialize_with = "data_read")]
    data: Arc<[u8]>,
    #[serde(deserialize_with = "bounded::<_, _, MAX_RELS>")]
    rels: Vec<PreservedRel>,
}

fn data_write<S: Serializer>(data: &Arc<[u8]>, serializer: S) -> Result<S::Ok, S::Error> {
    crate::b64::serialize(data, serializer)
}

fn data_read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Arc<[u8]>, D::Error> {
    let text = String::deserialize(deserializer)?;
    if text.len() > MAX_PRESERVED_PART_BYTES.div_ceil(3) * 4 {
        return Err(D::Error::custom("chart-sheet part exceeds its byte limit"));
    }
    crate::b64::decode_limited(&text, MAX_PRESERVED_PART_BYTES)
        .map(Arc::from)
        .ok_or_else(|| D::Error::custom("invalid or oversized chart-sheet bytes"))
}

fn bounded<'de, D: Deserializer<'de>, T: Deserialize<'de>, const LIMIT: usize>(deserializer: D) -> Result<Vec<T>, D::Error> {
    struct Items<T, const LIMIT: usize>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const LIMIT: usize> Visitor<'de> for Items<T, LIMIT> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "at most {LIMIT} chart-sheet items")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = seq.next_element()? {
                if items.len() == LIMIT {
                    return Err(A::Error::custom("too many chart-sheet items"));
                }
                items.push(item);
            }
            Ok(items)
        }
    }
    deserializer.deserialize_seq(Items::<T, LIMIT>(PhantomData))
}

fn rel_bytes(rels: &[PreservedRel]) -> usize {
    rels.iter().fold(0usize, |n, r| n.saturating_add(r.id.len()).saturating_add(r.rel_type.len()).saturating_add(r.target.len()))
}

impl Part {
    fn byte_len(&self) -> usize {
        self.data.len().saturating_add(self.name.len()).saturating_add(self.content_type.len()).saturating_add(rel_bytes(&self.rels))
    }
}

fn parts<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Part>, D::Error> {
    parts_with_limits(deserializer, MAX_PRESERVED_PARTS, MAX_PRESERVED_BYTES)
}

fn parts_with_limits<'de, D: Deserializer<'de>>(deserializer: D, count_limit: usize, byte_limit: usize) -> Result<Vec<Part>, D::Error> {
    struct Parts {
        count_limit: usize,
        byte_limit: usize,
    }
    impl<'de> Visitor<'de> for Parts {
        type Value = Vec<Part>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a bounded chart-sheet package graph")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut parts = Vec::new();
            let mut bytes = 0usize;
            while let Some(part) = seq.next_element::<Part>()? {
                bytes = bytes.saturating_add(part.byte_len());
                if parts.len() == self.count_limit || bytes > self.byte_limit {
                    return Err(A::Error::custom("chart-sheet graph exceeds its part or byte limit"));
                }
                parts.push(part);
            }
            Ok(parts)
        }
    }
    deserializer.deserialize_seq(Parts { count_limit, byte_limit })
}

/// Native chart parts use package-relative names without aliases. Relationship parts are
/// emitted separately from their validated owners.
fn key(name: &str) -> Option<String> {
    let safe = !name.is_empty()
        && !name.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '?' | '#' | '%'))
        && name.split('/').all(|s| !s.is_empty() && s != "." && s != ".." && !s.eq_ignore_ascii_case("_rels"))
        && !name.to_ascii_lowercase().ends_with(".rels")
        && !name.eq_ignore_ascii_case("[Content_Types].xml");
    safe.then(|| name.to_ascii_lowercase())
}

fn rels_valid(rels: &[PreservedRel]) -> bool {
    let mut ids = HashSet::new();
    rels.len() <= MAX_RELS
        && rels.iter().all(|r| {
            !r.id.is_empty()
                && !r.rel_type.is_empty()
                && !r.target.is_empty()
                && ![&r.id, &r.rel_type, &r.target].iter().any(|s| s.chars().any(char::is_control))
                && ids.insert(r.id.as_str())
        })
}

fn chart_sheet_rel(rel: &PreservedRel) -> bool {
    !rel.external && office_kind(&rel.rel_type) == Some("chartsheet")
}

fn office_kind(rel_type: &str) -> Option<&str> {
    rel_type.strip_prefix(TRANSITIONAL_REL).or_else(|| rel_type.strip_prefix(STRICT_REL))
}

/// The native projection keeps only typed chart content in its package folders.
fn chart_part_matches(rel_type: &str, name: &str, content_type: &str) -> bool {
    let kind = office_kind(rel_type).or(match rel_type {
        "http://schemas.microsoft.com/office/2014/relationships/chartEx" => Some("chartEx"),
        "http://schemas.microsoft.com/office/2011/relationships/chartStyle" => Some("chartStyle"),
        "http://schemas.microsoft.com/office/2011/relationships/chartColorStyle" => Some("chartColorStyle"),
        "http://schemas.microsoft.com/office/2007/relationships/hdphoto" => Some("hdphoto"),
        _ => None,
    });
    let Some(kind) = kind else { return false };
    let in_charts = name.starts_with("xl/charts/");
    let in_drawings = name.starts_with("xl/drawings/");
    let (owned, expected_type) = match kind {
        "chartsheet" => (name.starts_with("xl/chartsheets/"), CHART_SHEET_TYPE),
        "drawing" => (in_drawings, "application/vnd.openxmlformats-officedocument.drawing+xml"),
        "chart" => (in_charts, "application/vnd.openxmlformats-officedocument.drawingml.chart+xml"),
        "chartEx" => (in_charts, "application/vnd.ms-office.chartex+xml"),
        "chartStyle" => (in_charts, "application/vnd.ms-office.chartstyle+xml"),
        "chartColorStyle" => (in_charts, "application/vnd.ms-office.chartcolorstyle+xml"),
        "chartUserShapes" => (in_drawings || in_charts, "application/vnd.openxmlformats-officedocument.drawingml.chartshapes+xml"),
        "printerSettings" => (name.starts_with("xl/printersettings/"), "application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings"),
        "themeOverride" => {
            (name.starts_with("xl/theme/") && name != "xl/theme/theme1.xml", "application/vnd.openxmlformats-officedocument.themeOverride+xml")
        }
        "package" => (name.starts_with("xl/embeddings/"), "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        "oleObject" => (name.starts_with("xl/embeddings/"), "application/vnd.openxmlformats-officedocument.oleObject"),
        "image" | "hdphoto" => {
            let is_image = content_type.split_once('/').is_some_and(|(t, s)| t.eq_ignore_ascii_case("image") && !s.is_empty());
            return name.starts_with("xl/media/") && is_image;
        }
        _ => return false,
    };
    owned && content_type.eq_ignore_ascii_case(expected_type)
}

/// Validate every edge, even when its target already appeared elsewhere in the graph.
fn chart_target(rel: &PreservedRel, parts: &HashMap<String, &Part>) -> Result<String, &'static str> {
    let target = key(&rel.target).ok_or("invalid internal chart-sheet target")?;
    let part = parts.get(&target).ok_or("chart-sheet relationship leaves its graph")?;
    if !chart_part_matches(&rel.rel_type, &target, &part.content_type) {
        return Err("chart-sheet relationship has an incompatible package part");
    }
    Ok(target)
}

fn sheet_name_valid(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 31 && !name.chars().any(|c| c.is_control() || matches!(c, ':' | '\\' | '/' | '?' | '*' | '[' | ']'))
}

fn sheet_bytes(sheet: &PreservedSheet) -> usize {
    sheet.name.len().saturating_add(sheet.rel_id.len())
}

impl ChartSheets {
    fn validate(&self) -> Result<(), &'static str> {
        self.validate_with_budget(MAX_PRESERVED_BYTES)
    }

    fn validate_with_budget(&self, byte_limit: usize) -> Result<(), &'static str> {
        if self.sheets.len() > MAX_PRESERVED_PARTS || self.parts.len() > MAX_PRESERVED_PARTS || !rels_valid(&self.rels) {
            return Err("invalid chart-sheet roots or limits");
        }
        let mut bytes = rel_bytes(&self.rels);
        let mut names = HashSet::new();
        for sheet in &self.sheets {
            bytes = bytes.saturating_add(sheet_bytes(sheet));
            if !sheet_name_valid(&sheet.name)
                || !names.insert(sheet.name.to_ascii_lowercase())
                || !self.rels.iter().any(|r| r.id == sheet.rel_id && chart_sheet_rel(r))
            {
                return Err("invalid chart-sheet entry or relationship owner");
            }
        }
        if self.rels.iter().any(|r| !chart_sheet_rel(r) || !self.sheets.iter().any(|s| s.rel_id == r.id)) {
            return Err("relationship is not owned by a chart sheet");
        }
        let mut by_name = HashMap::new();
        for part in &self.parts {
            bytes = bytes.saturating_add(part.byte_len());
            let name = key(&part.name).ok_or("invalid chart-sheet package path")?;
            if part.data.len() > MAX_PRESERVED_PART_BYTES
                || bytes > byte_limit
                || part.content_type.is_empty()
                || part.content_type.chars().any(char::is_control)
                || !rels_valid(&part.rels)
                || by_name.insert(name, part).is_some()
            {
                return Err("invalid, duplicate or oversized chart-sheet part");
            }
        }
        let mut queue = VecDeque::new();
        for root in &self.rels {
            queue.push_back((chart_target(root, &by_name)?, 0));
        }
        let mut seen = HashSet::new();
        while let Some((name, depth)) = queue.pop_front() {
            if !seen.insert(name.clone()) {
                continue;
            }
            if depth > MAX_CHAIN {
                return Err("chart-sheet relationships are nested too deeply");
            }
            let part = by_name.get(&name).ok_or("chart-sheet relationship leaves its graph")?;
            for rel in &part.rels {
                if rel.external {
                    // Chart parts are kept as opaque XML. An unsupported external edge may be
                    // referenced by an r:id in that XML; retaining the owner after dropping the
                    // edge would make a dangling relationship. Hyperlinks are the supported
                    // external chart-sheet relationship and are never followed here.
                    if office_kind(&rel.rel_type) != Some("hyperlink") {
                        return Err("unsupported external chart-sheet relationship");
                    }
                } else {
                    queue.push_back((chart_target(rel, &by_name)?, depth + 1));
                }
            }
        }
        if seen.len() != self.parts.len() {
            return Err("native chart-sheet graph contains unowned parts");
        }
        Ok(())
    }
}

struct ChartSource<'a> {
    roots: HashMap<&'a str, Option<&'a PreservedRel>>,
    parts: HashMap<String, Option<(usize, &'a PreservedPart)>>,
}

impl<'a> ChartSource<'a> {
    fn new(preserved: &'a Preserved) -> Self {
        let mut roots = HashMap::new();
        for rel in &preserved.rels {
            roots.entry(rel.id.as_str()).and_modify(|slot| *slot = None).or_insert(Some(rel));
        }
        let mut parts = HashMap::new();
        for (i, part) in preserved.parts.iter().enumerate() {
            parts.entry(part.name.to_ascii_lowercase()).and_modify(|slot| *slot = None).or_insert(Some((i, part)));
        }
        Self { roots, parts }
    }

    fn select(&self, sheets: &[PreservedSheet], byte_limit: usize) -> Result<ChartSheets, &'static str> {
        if sheets.len() > MAX_PRESERVED_PARTS {
            return Err("too many chart sheets");
        }
        let mut ids = HashSet::new();
        let mut rels = Vec::new();
        let mut queue = VecDeque::new();
        for sheet in sheets {
            if !ids.insert(sheet.rel_id.as_str()) {
                continue;
            }
            let rel = self.roots.get(sheet.rel_id.as_str()).and_then(|r| *r).ok_or("missing or ambiguous chart-sheet relationship")?;
            if !chart_sheet_rel(rel) {
                return Err("invalid chart-sheet relationship");
            }
            queue.push_back(rel.target.to_ascii_lowercase());
            rels.push(rel.clone());
        }
        let mut seen = HashSet::new();
        let mut parts = Vec::new();
        while let Some(name) = queue.pop_front() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let (i, part) = self.parts.get(&name).and_then(|p| *p).ok_or("missing or ambiguous retained chart-sheet part")?;
            if !part.dxfs.is_empty() || !part.num_fmts.is_empty() {
                return Err("chart-sheet part requires unsupported style remapping");
            }
            queue.extend(part.rels.iter().filter(|r| !r.external).map(|r| r.target.to_ascii_lowercase()));
            parts.push((
                i,
                Part { name: part.name.clone(), content_type: part.content_type.clone(), data: part.data.clone(), rels: part.rels.clone() },
            ));
        }
        parts.sort_unstable_by_key(|(i, _)| *i);
        let charts = ChartSheets { sheets: sheets.to_vec(), rels, parts: parts.into_iter().map(|(_, part)| part).collect() };
        charts.validate_with_budget(byte_limit)?;
        Ok(charts)
    }
}

/// Keep valid chart sheets in source order, counting shared parts once. This projection never
/// modifies the original workbook, so a subsequent XLSX save can still use the imported graphs.
fn select(preserved: &Preserved, byte_limit: usize) -> (ChartSheets, Vec<&PreservedSheet>) {
    let source = ChartSource::new(preserved);
    if let Ok(charts) = source.select(&preserved.sheets, byte_limit) {
        return (charts, vec![]);
    }

    let mut selected = ChartSheets { sheets: vec![], rels: vec![], parts: vec![] };
    let mut names = HashSet::new();
    let mut roots = HashSet::new();
    let mut parts = HashSet::new();
    let mut bytes = 0usize;
    let mut omitted = Vec::new();
    for sheet in &preserved.sheets {
        let name = sheet.name.to_ascii_lowercase();
        let next = bytes.saturating_add(sheet_bytes(sheet));
        if !sheet_name_valid(&sheet.name) || names.contains(&name) || selected.sheets.len() == MAX_PRESERVED_PARTS || next > byte_limit {
            omitted.push(sheet);
            continue;
        }
        if roots.contains(&sheet.rel_id) {
            // An accepted root already owns all the parts of this chart.
            names.insert(name);
            selected.sheets.push(sheet.clone());
            bytes = next;
            continue;
        }

        let Ok(chart) = source.select(std::slice::from_ref(sheet), byte_limit) else {
            omitted.push(sheet);
            continue;
        };
        let new_parts: Vec<_> = chart.parts.into_iter().filter(|p| !parts.contains(&p.name.to_ascii_lowercase())).collect();
        let chart_bytes = new_parts.iter().fold(rel_bytes(&chart.rels), |n, part| n.saturating_add(part.byte_len()));
        if selected.rels.len() == MAX_RELS
            || selected.parts.len().saturating_add(new_parts.len()) > MAX_PRESERVED_PARTS
            || next.saturating_add(chart_bytes) > byte_limit
        {
            omitted.push(sheet);
            continue;
        }

        bytes = next.saturating_add(chart_bytes);
        names.insert(name);
        roots.insert(sheet.rel_id.clone());
        selected.sheets.push(sheet.clone());
        selected.rels.extend(chart.rels);
        for part in new_parts {
            parts.insert(part.name.to_ascii_lowercase());
            selected.parts.push(part);
        }
    }
    // Every added graph passed native validation; adding it preserved name and id
    // uniqueness, shared part identity and the combined limits.
    debug_assert!(selected.validate_with_budget(byte_limit).is_ok());
    (selected, omitted)
}

impl Preserved {
    /// Chart sheets that the native workbook format will omit. XLSX keeps its original graphs.
    pub fn native_chart_sheet_omissions(&self) -> Vec<&PreservedSheet> {
        if self.sheets.is_empty() { vec![] } else { select(self, MAX_PRESERVED_BYTES).1 }
    }

    /// Chart sheets omitted because their opaque graphs contain unsupported external edges.
    pub fn native_chart_sheet_unsupported_external_relationships(&self) -> Vec<&PreservedSheet> {
        let source = ChartSource::new(self);
        self.sheets
            .iter()
            .filter(|sheet| {
                matches!(source.select(std::slice::from_ref(*sheet), MAX_PRESERVED_BYTES), Err("unsupported external chart-sheet relationship"))
            })
            .collect()
    }
}

pub(crate) fn is_empty(preserved: &Option<Arc<Preserved>>) -> bool {
    preserved.as_ref().is_none_or(|p| p.sheets.is_empty())
}

pub(crate) fn serialize<S: Serializer>(preserved: &Option<Arc<Preserved>>, serializer: S) -> Result<S::Ok, S::Error> {
    let Some(preserved) = preserved else { return serializer.serialize_none() };
    let (charts, _) = select(preserved, MAX_PRESERVED_BYTES);
    if charts.sheets.is_empty() { serializer.serialize_none() } else { charts.serialize(serializer) }
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Arc<Preserved>>, D::Error> {
    // Read as a value first: a field this build can't read or won't accept then costs the file
    // its chart sheets, not its worksheets.
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(None);
    }
    let Some(charts) = serde_json::from_value::<ChartSheets>(value).ok().filter(|charts| charts.validate().is_ok()) else {
        return Ok(Some(Arc::new(Preserved { chart_sheets_unreadable: true, ..Default::default() })));
    };
    if charts.sheets.is_empty() {
        return Ok(None);
    }
    Ok(Some(Arc::new(Preserved {
        sheets: charts.sheets,
        rels: charts.rels,
        parts: charts
            .parts
            .into_iter()
            .map(|p| PreservedPart { name: p.name, content_type: p.content_type, data: p.data, rels: p.rels, ..Default::default() })
            .collect(),
        ..Default::default()
    })))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::Workbook;

    fn native_graph() -> serde_json::Value {
        let rel = |id: &str, kind: &str, target: &str| {
            json!({
                "id": id, "rel_type": format!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}"),
                "target": target, "external": false
            })
        };
        let part = |name: &str, content_type: &str, data: &str, rels: serde_json::Value| {
            json!({
                "name": name, "content_type": content_type, "data": crate::b64::encode(data.as_bytes()), "rels": rels
            })
        };
        json!({
            "sheets": [{"name": "Chart1", "visibility": "Visible", "rel_id": "rId1", "before": 0, "sheet_id": 2}],
            "rels": [rel("rId1", "chartsheet", "xl/chartsheets/sheet1.xml")],
            "parts": [
                part("xl/chartsheets/sheet1.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml", "<chartsheet/>", json!([rel("rId1", "drawing", "xl/drawings/drawing1.xml")])),
                part("xl/drawings/drawing1.xml", "application/vnd.openxmlformats-officedocument.drawing+xml", "<wsDr/>", json!([rel("rId1", "chart", "xl/charts/chart1.xml")])),
                part("xl/charts/chart1.xml", "application/vnd.openxmlformats-officedocument.drawingml.chart+xml", "<chartSpace/>", json!([rel("rId1", "chartStyle", "xl/charts/style1.xml"), rel("rId2", "image", "xl/media/image1.svg")])),
                part("xl/charts/style1.xml", "application/vnd.ms-office.chartstyle+xml", "<chartStyle/>", json!([])),
                part("xl/media/image1.svg", "image/svg+xml", "<svg xmlns=\"http://www.w3.org/2000/svg\"/>", json!([]))
            ]
        })
    }

    #[test]
    fn chart_relationships_match_the_owned_part_and_its_content_type() -> Result<(), Box<dyn std::error::Error>> {
        let graph: ChartSheets = serde_json::from_value(native_graph())?;
        let parts = graph.parts.iter().map(|part| (key(&part.name).unwrap(), part)).collect();
        let chart = &graph.parts[2];
        let style = &chart.rels[0];
        let image = &chart.rels[1];
        assert!(chart_target(style, &parts).is_ok());
        assert!(chart_target(image, &parts).is_ok());

        // An ordinary chart style and a picture have different roles in the same chart.
        let wrong_type = PreservedRel { target: style.target.clone(), ..image.clone() };
        assert!(chart_target(&wrong_type, &parts).is_err());

        // Matching media types still need a location owned by that kind of chart part.
        let image_part = parts.get(&image.target).ok_or("fixture image")?;
        let style_part = parts.get(&style.target).ok_or("fixture style")?;
        assert!(!chart_part_matches(&image.rel_type, "xl/charts/preview.svg", &image_part.content_type));
        assert!(!chart_part_matches(&image.rel_type, &image.target, &style_part.content_type));
        Ok(())
    }

    /// A chart's OLE embedding and HD Photo are kept like its other parts: each is accepted in the
    /// folder and with the content type its kind uses, and a kind outside the list still makes the
    /// graph unreadable.
    #[test]
    fn native_chart_sheets_keep_ole_embeddings_and_hd_photos_where_their_kind_belongs() -> Result<(), Box<dyn std::error::Error>> {
        const OLE_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject";
        const PHOTO_REL: &str = "http://schemas.microsoft.com/office/2007/relationships/hdphoto";
        const OLE_TYPE: &str = "application/vnd.openxmlformats-officedocument.oleObject";
        let part = |name: &str, content_type: &str| json!({ "name": name, "content_type": content_type, "data": crate::b64::encode(b"bytes"), "rels": json!([]) });
        // The chart (part 2) keeps its style and picture and also reaches one embedded part through `kind`.
        let graph = |kind: &str, target: &str, extra: serde_json::Value| {
            let mut graph = native_graph();
            if let Some(rels) = graph["parts"][2]["rels"].as_array_mut() {
                rels.push(json!({ "id": "rId3", "rel_type": kind, "target": target, "external": false }));
            }
            if let Some(parts) = graph["parts"].as_array_mut() {
                parts.push(extra);
            }
            graph
        };
        let accepted = |graph: serde_json::Value| -> Result<bool, serde_json::Error> {
            let mut book = serde_json::to_value(Workbook::new())?;
            book["chart_sheets"] = graph;
            let book: Workbook = serde_json::from_value(book)?;
            Ok(book.preserved.is_some_and(|p| !p.chart_sheets_unreadable && p.sheets.len() == 1))
        };
        let ole = part("xl/embeddings/oleObject1.bin", OLE_TYPE);
        let photo = part("xl/media/hdphoto1.wdp", "image/vnd.ms-photo");

        // Accepted: the OLE object in the embeddings folder, and the HD Photo in the media folder.
        let mut ole_graph = graph(OLE_REL, "xl/embeddings/oleObject1.bin", ole.clone());
        assert!(accepted(ole_graph.clone())?);
        let photo_graph = graph(PHOTO_REL, "xl/media/hdphoto1.wdp", photo);
        assert!(accepted(photo_graph.clone())?);

        // Rejected: the same kinds outside their folder or under the wrong content type.
        ole_graph["parts"][5]["name"] = json!("xl/media/oleObject1.bin");
        ole_graph["parts"][2]["rels"][2]["target"] = json!("xl/media/oleObject1.bin");
        assert!(!accepted(ole_graph)?);
        let mut wrong_type = photo_graph;
        wrong_type["parts"][5]["content_type"] = json!("application/octet-stream");
        assert!(!accepted(wrong_type)?);
        assert!(!accepted(graph(OLE_REL, "xl/embeddings/oleObject1.bin", part("xl/embeddings/oleObject1.bin", "image/png")))?);

        // Rejected: a kind outside the list, even when it points at a valid embedded part.
        let unlisted = graph("http://schemas.openxmlformats.org/officeDocument/2006/relationships/vbaProject", "xl/embeddings/oleObject1.bin", ole);
        assert!(!accepted(unlisted)?);
        Ok(())
    }

    /// Whether the workbook opened with its worksheet and none of its chart sheets.
    fn rejected(book: serde_json::Value) -> Result<bool, serde_json::Error> {
        let book: Workbook = serde_json::from_value(book)?;
        Ok(book.sheets.len() == 1 && book.preserved.is_some_and(|p| p.chart_sheets_unreadable && p.sheets.is_empty() && p.parts.is_empty()))
    }

    #[test]
    fn chart_sheet_fields_from_a_newer_version_are_ignored() -> Result<(), Box<dyn std::error::Error>> {
        let mut book = serde_json::to_value(Workbook::new())?;
        book["chart_sheets"] = native_graph();
        book["chart_sheets"]["later"] = json!(true);
        book["chart_sheets"]["parts"][0]["later"] = json!(true);
        let book: Workbook = serde_json::from_value(book)?;
        assert!(book.preserved.is_some_and(|p| !p.chart_sheets_unreadable && p.sheets.len() == 1));
        Ok(())
    }

    #[test]
    fn native_chart_sheets_reject_package_paths_and_relationships_outside_their_graph() -> Result<(), Box<dyn std::error::Error>> {
        let base = native_graph();
        let mut book = serde_json::to_value(Workbook::new())?;
        book["chart_sheets"] = base.clone();
        let valid: Workbook = serde_json::from_value(book.clone())?;
        assert_eq!(valid.preserved.as_ref().map(|p| p.sheets.len()), Some(1));
        for bad in ["../outside.xml", "/xl/chartsheets/sheet1.xml", "xl/../sheet1.xml", "xl\\sheet1.xml", "C:/sheet1.xml", "xl/_rels/a.rels"] {
            let mut poisoned = book.clone();
            poisoned["chart_sheets"]["parts"][0]["name"] = json!(bad);
            poisoned["chart_sheets"]["rels"][0]["target"] = json!(bad);
            assert!(rejected(poisoned)?, "{bad}");
        }
        for change in 0..7 {
            let mut poisoned = book.clone();
            let graph = &mut poisoned["chart_sheets"];
            match change {
                0 => graph["rels"][0]["target"] = json!("xl/missing.xml"),
                1 => graph["rels"][0]["rel_type"] = json!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"),
                2 => graph["parts"][0]["rels"] = json!([{"id": "rId1", "rel_type": "image", "target": "xl/missing.png", "external": false}]),
                3 => {
                    let duplicate = graph["parts"][0].clone();
                    graph["parts"].as_array_mut().ok_or("parts")?.push(duplicate);
                }
                4 => {
                    let mut unowned = graph["parts"][0].clone();
                    unowned["name"] = json!("xl/chartsheets/unowned.xml");
                    graph["parts"].as_array_mut().ok_or("parts")?.push(unowned);
                }
                5 => {
                    graph["parts"][1]["rels"][0]["rel_type"] = json!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable")
                }
                _ => graph["parts"][0]["data"] = json!("invalid!"),
            }
            assert!(rejected(poisoned)?, "mutation {change}");
        }
        // An external relationship stays opaque; it is not mistaken for a missing package part.
        book["chart_sheets"]["parts"][0]["rels"].as_array_mut().ok_or("rels")?.push(json!({
            "id": "rId2", "rel_type": "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink",
            "target": "https://example.invalid/chart?view=1&label=two", "external": true
        }));
        let linked_chart_sheet = br#"<chartsheet xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><extLst><ext uri="urn:example:inert"><future r:id="rId2"/></ext></extLst></chartsheet>"#;
        book["chart_sheets"]["parts"][0]["data"] = json!(crate::b64::encode(linked_chart_sheet));
        let mut unsupported = book.clone();
        unsupported["chart_sheets"]["parts"][0]["rels"].as_array_mut().ok_or("rels")?.push(json!({
            "id": "rId3", "rel_type": "http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalData",
            "target": "https://example.invalid/source", "external": true
        }));
        assert!(rejected(unsupported)?);
        let mut alias = book["chart_sheets"]["sheets"][0].clone();
        alias["name"] = json!("Another chart");
        book["chart_sheets"]["sheets"].as_array_mut().ok_or("sheets")?.push(alias);
        let mut external: Workbook = serde_json::from_value(book)?;
        assert!(external.preserved.as_ref().is_some_and(|p| p.parts.iter().any(|q| q.rels.iter().any(|r| r.external))));
        let preserved = Arc::make_mut(external.preserved.as_mut().ok_or("preserved")?);
        preserved.parts.push(PreservedPart { name: "docProps/custom.xml".into(), data: Arc::from(&b"<private/>"[..]), ..Default::default() });
        let saved = serde_json::to_value(&external)?;
        assert!(saved["chart_sheets"]["parts"].as_array().ok_or("parts")?.iter().any(|part| {
            part["rels"].as_array().is_some_and(|rels| {
                rels.iter().any(|rel| {
                    rel["external"] == true
                        && rel["rel_type"] == "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink"
                        && rel["target"] == "https://example.invalid/chart?view=1&label=two"
                })
            })
        }));
        assert!(saved["chart_sheets"]["parts"].as_array().ok_or("parts")?.iter().all(|p| p["name"] != "docProps/custom.xml"));
        Ok(())
    }

    #[test]
    fn native_chart_save_budget_omits_only_the_charts_that_do_not_fit() -> Result<(), Box<dyn std::error::Error>> {
        let mut native = serde_json::to_value(Workbook::new())?;
        native["chart_sheets"] = native_graph();
        let mut book: Workbook = serde_json::from_value(native)?;
        let preserved = Arc::make_mut(book.preserved.as_mut().ok_or("missing chart sheet")?);
        let first = preserved.sheets.first().ok_or("missing first chart sheet")?.clone();
        let root = preserved.rels.first().ok_or("missing chart root")?.clone();
        let root_part = preserved.parts.iter().find(|p| p.name == root.target).ok_or("missing chart part")?;
        let second_part = "xl/chartsheets/sheet2.xml".to_owned();
        preserved.parts.push(PreservedPart { name: second_part.clone(), ..root_part.clone() });
        preserved.rels.push(PreservedRel { id: "second".into(), target: second_part, ..root });
        preserved.sheets.push(PreservedSheet { name: "Second".into(), rel_id: "second".into(), ..first.clone() });
        preserved.sheets.push(PreservedSheet { name: "Shared".into(), ..first.clone() });

        let small = ChartSource::new(preserved).select(std::slice::from_ref(&first), MAX_PRESERVED_BYTES)?;
        let budget = rel_bytes(&small.rels)
            + small.parts.iter().map(Part::byte_len).sum::<usize>()
            + sheet_bytes(&first)
            + sheet_bytes(preserved.sheets.last().ok_or("missing shared chart")?);
        let (kept, dropped) = select(preserved, budget);
        kept.validate_with_budget(budget)?;
        assert_eq!(dropped.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Second"]);
        assert_eq!(kept.sheets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), [first.name.as_str(), "Shared"]);
        assert_eq!(kept.parts.len(), small.parts.len(), "shared parts count once");
        assert_eq!(preserved.sheets.len(), 3, "the save did not edit the workbook");
        Ok(())
    }

    #[test]
    fn native_chart_sheet_graphs_share_part_and_byte_limits() -> Result<(), Box<dyn std::error::Error>> {
        let graph = native_graph();
        let valid: ChartSheets = serde_json::from_value(graph.clone())?;
        valid.validate()?;
        let count = valid.parts.len();
        let bytes = valid.parts.iter().map(Part::byte_len).sum();
        let at_limit = parts_with_limits(graph["parts"].clone(), count, bytes)?;
        assert_eq!(at_limit.len(), count);
        assert!(parts_with_limits(graph["parts"].clone(), count - 1, bytes).is_err());
        assert!(parts_with_limits(graph["parts"].clone(), count, bytes - 1).is_err());
        Ok(())
    }
}
