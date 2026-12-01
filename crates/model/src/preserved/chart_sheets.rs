//! Native JSON retains only the workbook's chart-sheet graph, not all opaque XLSX content.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use serde::de::{Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{
    CHART_SHEET_RELATIONSHIPS, MAX_PRESERVED_BYTES, MAX_PRESERVED_PART_BYTES, MAX_PRESERVED_PARTS, Preserved, PreservedPart, PreservedRel,
    PreservedSheet, REWRITTEN_RELATIONSHIPS,
};

const MAX_RELS: usize = 10_000;
const MAX_CHAIN: usize = 16;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartSheets {
    #[serde(deserialize_with = "bounded::<_, _, MAX_PRESERVED_PARTS>")]
    sheets: Vec<PreservedSheet>,
    #[serde(deserialize_with = "bounded::<_, _, MAX_RELS>")]
    rels: Vec<PreservedRel>,
    #[serde(deserialize_with = "parts")]
    parts: Vec<Part>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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

/// The writer uses package-relative names. Aliases, relationship parts and traversal are not
/// native payload parts; relationships are emitted separately from their validated owners.
fn key(name: &str) -> Option<String> {
    let safe = !name.is_empty()
        && !name.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '?' | '#'))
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
                && (r.external || {
                    let kind = r.rel_type.rsplit('/').next().unwrap_or("");
                    key(&r.target).is_some()
                        && (!REWRITTEN_RELATIONSHIPS.iter().any(|k| k.eq_ignore_ascii_case(kind))
                            || CHART_SHEET_RELATIONSHIPS.iter().any(|k| k.eq_ignore_ascii_case(kind)))
                })
        })
}

fn chart_sheet_rel(rel: &PreservedRel) -> bool {
    !rel.external
        && [
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet",
            "http://purl.oclc.org/ooxml/officeDocument/relationships/chartsheet",
        ]
        .contains(&rel.rel_type.as_str())
}

impl ChartSheets {
    fn validate(&self) -> Result<(), &'static str> {
        if self.sheets.len() > MAX_PRESERVED_PARTS || self.parts.len() > MAX_PRESERVED_PARTS || !rels_valid(&self.rels) {
            return Err("invalid chart-sheet roots or limits");
        }
        let mut bytes = rel_bytes(&self.rels);
        let mut names = HashSet::new();
        for sheet in &self.sheets {
            bytes = bytes.saturating_add(sheet.name.len()).saturating_add(sheet.rel_id.len());
            if sheet.name.is_empty()
                || sheet.name.chars().count() > 31
                || sheet.name.chars().any(|c| c.is_control() || matches!(c, ':' | '\\' | '/' | '?' | '*' | '[' | ']'))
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
                || bytes > MAX_PRESERVED_BYTES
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
            let target = key(&root.target).ok_or("invalid chart-sheet target")?;
            let part = by_name.get(&target).ok_or("missing chart-sheet part")?;
            if part.content_type != "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml" {
                return Err("chart-sheet root has another part type");
            }
            queue.push_back((target, 0));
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
            for rel in part.rels.iter().filter(|r| !r.external) {
                queue.push_back((key(&rel.target).ok_or("invalid internal chart-sheet target")?, depth + 1));
            }
        }
        if seen.len() != self.parts.len() {
            return Err("native chart-sheet graph contains unowned parts");
        }
        Ok(())
    }
}

fn select(preserved: &Preserved) -> Result<ChartSheets, &'static str> {
    let rels: Vec<PreservedRel> = preserved.rels.iter().filter(|r| preserved.sheets.iter().any(|s| s.rel_id == r.id)).cloned().collect();
    let by_name: HashMap<String, &PreservedPart> = preserved.parts.iter().map(|p| (p.name.to_ascii_lowercase(), p)).collect();
    let mut queue: VecDeque<String> = rels.iter().filter(|r| !r.external).map(|r| r.target.to_ascii_lowercase()).collect();
    let mut seen = HashSet::new();
    while let Some(name) = queue.pop_front() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let part = by_name.get(&name).ok_or("missing retained chart-sheet part")?;
        queue.extend(part.rels.iter().filter(|r| !r.external).map(|r| r.target.to_ascii_lowercase()));
    }
    let mut parts = Vec::new();
    for p in preserved.parts.iter().filter(|p| seen.contains(&p.name.to_ascii_lowercase())) {
        if !p.dxfs.is_empty() || !p.num_fmts.is_empty() {
            return Err("chart-sheet part requires unsupported style remapping");
        }
        parts.push(Part { name: p.name.clone(), content_type: p.content_type.clone(), data: p.data.clone(), rels: p.rels.clone() });
    }
    let charts = ChartSheets { sheets: preserved.sheets.clone(), rels, parts };
    charts.validate()?;
    Ok(charts)
}

pub(crate) fn is_empty(preserved: &Option<Arc<Preserved>>) -> bool {
    preserved.as_ref().is_none_or(|p| p.sheets.is_empty())
}

pub(crate) fn serialize<S: Serializer>(preserved: &Option<Arc<Preserved>>, serializer: S) -> Result<S::Ok, S::Error> {
    match preserved {
        Some(p) => select(p).map_err(serde::ser::Error::custom)?.serialize(serializer),
        None => serializer.serialize_none(),
    }
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Arc<Preserved>>, D::Error> {
    let Some(charts) = Option::<ChartSheets>::deserialize(deserializer)? else { return Ok(None) };
    charts.validate().map_err(D::Error::custom)?;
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
            assert!(serde_json::from_value::<Workbook>(poisoned).is_err(), "{bad}");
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
            assert!(serde_json::from_value::<Workbook>(poisoned).is_err(), "mutation {change}");
        }
        // An external relationship stays opaque; it is not mistaken for a missing package part.
        book["chart_sheets"]["parts"][0]["rels"].as_array_mut().ok_or("rels")?.push(json!({
            "id": "rId2", "rel_type": "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink",
            "target": "https://example.test/chart?view=1&label=two", "external": true
        }));
        let mut alias = book["chart_sheets"]["sheets"][0].clone();
        alias["name"] = json!("Another chart");
        book["chart_sheets"]["sheets"].as_array_mut().ok_or("sheets")?.push(alias);
        let mut external: Workbook = serde_json::from_value(book)?;
        assert!(external.preserved.as_ref().is_some_and(|p| p.parts.iter().any(|q| q.rels.iter().any(|r| r.external))));
        let preserved = Arc::make_mut(external.preserved.as_mut().ok_or("preserved")?);
        preserved.parts.push(PreservedPart { name: "docProps/custom.xml".into(), data: Arc::from(&b"<private/>"[..]), ..Default::default() });
        let saved = serde_json::to_value(&external)?;
        assert!(saved["chart_sheets"]["parts"].as_array().ok_or("parts")?.iter().all(|p| p["name"] != "docProps/custom.xml"));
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
