use super::*;

use crate::document_properties::{CONTENT_TYPE as CUSTOM_PROPERTIES_CONTENT_TYPE, PropertyRoots, SourceProperties};

#[derive(Clone)]
struct RawRelationships {
    rels: Vec<PreservedRel>,
    custom_roots: PropertyRoots,
    leaf: bool,
}

fn strict_relationships() -> craft_xml::Options<'static> {
    craft_xml::Options::local().strict().with_limits(craft_xml::Limits {
        max_input: MAX_META as usize,
        max_depth: xml::MAX_DEPTH,
        max_elements: xml::MAX_XML_NODES,
        ..Default::default()
    })
}

fn is_custom_property_type(ty: Option<&str>) -> bool {
    ty.is_some_and(|ty| kind(ty).eq_ignore_ascii_case("custom-properties"))
}

fn incomplete_roots(has_custom_root: bool) -> RawRelationships {
    let custom_roots = if has_custom_root { PropertyRoots::IncompleteWithEvidence } else { PropertyRoots::Unknown };
    RawRelationships { rels: vec![], custom_roots, leaf: false }
}

/// A part's relationships with full type URIs. `Ok(vec![])` when it has none; an error when the
/// rels part is damaged or too large (its part then can't be kept faithfully).
fn raw_rels(cx: &mut Ctx<'_>, part: &str) -> Result<Vec<PreservedRel>, String> {
    raw_rels_with_intent(cx, part, false).map(|source| source.rels)
}

/// Counts original records before filtering. Package roots always require complete metadata;
/// a custom property's outgoing metadata is certified only when requested. Other retained
/// graphs keep the same lenient relationship reader.
fn raw_rels_with_intent(cx: &mut Ctx<'_>, part: &str, certify_leaf: bool) -> Result<RawRelationships, String> {
    let name = rels_part_name(part);
    let bytes = match cx.pkg.read_optional_limited(&name, MAX_META) {
        Ok(Some(b)) => b,
        Ok(None) if part.is_empty() => return Ok(incomplete_roots(false)),
        Ok(None) => return Ok(RawRelationships { rels: vec![], custom_roots: PropertyRoots::Complete(0), leaf: certify_leaf }),
        Err(e) => return Err(e.to_string()),
    };
    let root = match xml::parse(&bytes) {
        Ok(root) => root,
        Err(_) if part.is_empty() => {
            // A broken package root may still have a readable prefix with a typed relationship.
            // It supplies evidence of loss without supplying any relationships to retain.
            let (partial, _) = strict_relationships().parse_streaming_partial::<craft_xml::Error>(&bytes, &[], |_| Ok(()));
            let has_custom_root = partial
                .as_ref()
                .filter(|root| root.local() == "Relationships")
                .is_some_and(|root| root.children("Relationship").any(|r| is_custom_property_type(r.attr("Type"))));
            return Ok(incomplete_roots(has_custom_root));
        }
        Err(e) => return Err(format!("{name}: {e}")),
    };
    let (dir, _) = package::split_dir(part);
    let mut out = vec![];
    let mut custom_roots = 0;
    let mut original_rels = 0;
    for r in root.kids("Relationship") {
        original_rels += 1;
        if is_custom_property_type(r.attr("Type")) {
            custom_roots += 1;
        }
        if out.len() >= MAX_RELS {
            if part.is_empty() {
                let has_custom_root =
                    custom_roots > 0 || root.kids("Relationship").skip(original_rels).any(|r| is_custom_property_type(r.attr("Type")));
                return Ok(incomplete_roots(has_custom_root));
            }
            return Err(format!("{name}: too many relationships"));
        }
        let (Some(id), Some(target)) = (r.attr("Id"), r.attr("Target")) else { continue };
        let external = r.attr("TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("External"));
        out.push(PreservedRel {
            id: id.to_string(),
            rel_type: r.attr("Type").unwrap_or("").to_string(),
            // See `names_part`.
            target: if external || target.starts_with('#') { target.to_string() } else { package::resolve(dir, target) },
            external,
        });
    }
    drop(root);
    let complete = (!part.is_empty() && !certify_leaf) || strict_relationships().parse(&bytes).is_ok_and(|root| root.local() == "Relationships");
    let custom_roots = match (complete, custom_roots) {
        (true, count) => PropertyRoots::Complete(count),
        (false, 0) => PropertyRoots::Unknown,
        (false, _) => PropertyRoots::IncompleteWithEvidence,
    };
    Ok(RawRelationships { rels: out, custom_roots, leaf: certify_leaf && complete && original_rels == 0 })
}

// ---------------------------------------------------------------- reading

/// The `<sheet>` entries of the workbook that are chart sheets, each with the number of worksheets
/// (model sheets) before it.
fn chart_sheet_entries<'a>(wb_xml: &'a xml::El, wb_rels: &[PreservedRel], file_to_model: &[Option<usize>]) -> Vec<(usize, &'a xml::El)> {
    let mut out = vec![];
    let mut worksheets = 0usize;
    for (i, se) in wb_xml.child("sheets").into_iter().flat_map(|s| s.kids("sheet")).enumerate() {
        if file_to_model.get(i).copied().flatten().is_some() {
            worksheets += 1;
        } else if se.attr("id").and_then(|id| wb_rels.iter().find(|r| r.id == id)).is_some_and(|r| is_kind(r, &["chartsheet"])) {
            out.push((worksheets, se));
        }
    }
    out
}

/// The groups of a sheet's drawing part, on their way from the drawing reader to
/// [`KeptReader::groups`].
pub struct DrawingGroups {
    part: String,
    /// See [`drawing_children`].
    decls: Vec<(String, String)>,
    /// The object number in messages and the XML of each child of the drawing's root that holds
    /// groups; `None` for one that can't be cut out.
    found: Vec<(usize, Option<String>)>,
}

impl DrawingGroups {
    /// Cuts `found`, the place of each child among the root's children and its object number, out
    /// of the drawing part `part`.
    pub fn cut(part: &str, xml: &[u8], found: &[(usize, usize)]) -> DrawingGroups {
        let text = xml::to_utf8(xml);
        let (decls, children) = std::str::from_utf8(&text).ok().and_then(drawing_children).unwrap_or_default();
        let cut = |child: usize| children.get(child).filter(|x| x.len() <= MAX_FRAGMENT).map(|x| x.to_string());
        DrawingGroups { part: part.to_string(), decls, found: found.iter().map(|(child, n)| (*n, cut(*child))).collect() }
    }
}

/// Collects kept content while a package is read.
pub struct KeptReader {
    on: bool,
    strict: bool,
    /// Package metadata and its pre-filter intent, read once before graph retention starts.
    package_rels: Result<RawRelationships, String>,
    defaults: HashMap<String, String>,
    overrides: HashMap<String, String>,
    budget: usize,
    parts_left: usize,
    /// The pictures read so far by part name, `None` for a part that turned out damaged: one that
    /// several sheets show is read and held once.
    pictures: HashMap<String, Option<PreservedPart>>,
    /// Whether the workbook's model database was dropped by the keep budget, whatever the part's
    /// name (`xl/model/item.data`, or another name a producer used): a cache sourced from a model
    /// the package held and the reader refused is unusable, whatever the part is called.
    model_dropped: bool,
    /// The model database when the reader could not keep it — above
    /// [`crate::passthrough::MAX_KEPT_PART`], or out of keep budget or part slots — which makes
    /// saving refuse rather than lose it.
    dropped_model: Option<DroppedPart>,
    /// Cache definition parts of the PivotTables kept with their sheets (source in another
    /// workbook, a data connection or the Data Model), kept with the workbook.
    pivot_caches: Vec<(String, KeptSource)>,
}

impl KeptReader {
    /// Whether unmodelled content is kept for this package (not for Strict Open XML files).
    pub fn keeps(&self) -> bool {
        self.on
    }

    pub fn new(cx: &mut Ctx<'_>) -> KeptReader {
        let mut k = KeptReader {
            on: true,
            strict: false,
            package_rels: raw_rels_with_intent(cx, "", false),
            defaults: HashMap::new(),
            overrides: HashMap::new(),
            budget: kept_total(),
            parts_left: kept_parts(),
            pictures: HashMap::new(),
            model_dropped: false,
            dropped_model: None,
            pivot_caches: vec![],
        };
        if let Ok(root) = &k.package_rels
            && root.rels.iter().any(|r| r.rel_type.starts_with("http://purl.oclc.org/"))
        {
            k.on = false;
            k.strict = true;
        }
        match cx.pkg.read_limited("[Content_Types].xml", MAX_META).ok().flatten().and_then(|b| xml::parse(&b).ok()) {
            Some(types) => {
                for d in types.kids("Default") {
                    if let (Some(e), Some(t)) = (d.attr("Extension"), d.attr("ContentType")) {
                        k.defaults.insert(e.to_ascii_lowercase(), t.to_string());
                    }
                }
                for o in types.kids("Override") {
                    if let (Some(p), Some(t)) = (o.attr("PartName"), o.attr("ContentType")) {
                        k.overrides.insert(normalize(p), t.to_string());
                    }
                }
            }
            None => k.on = false,
        }
        k
    }

    /// The model database the reader could not keep, if any, with the reason.
    ///
    /// Such a part can't be kept, so saving the workbook would lose the model: the writer refuses
    /// it instead ([`crate::IoError::DroppedPart`]).
    pub fn dropped_model(&self) -> Option<DroppedPart> {
        self.dropped_model.clone()
    }

    fn content_type(&self, part: &str) -> Option<String> {
        let key = normalize(part);
        if let Some(t) = self.overrides.get(&key) {
            return Some(t.clone());
        }
        let (_, file) = package::split_dir(&key);
        let ext = file.rsplit_once('.').map(|(_, e)| e)?;
        self.defaults.get(ext).cloned()
    }

    /// The parts reachable from `root` that aren't in `seen` yet. Fails (and keeps nothing) when the
    /// graph reaches rewritten content, a missing or damaged part, or a size limit.
    fn closure(&mut self, cx: &mut Ctx<'_>, root: &PreservedRel, seen: &HashSet<String>, through: &[&str]) -> Result<Vec<PreservedPart>, String> {
        if !names_part(root) {
            return Ok(vec![]);
        }
        let blocked = |r: &PreservedRel| rewritten(r) && !through.iter().any(|k| k.eq_ignore_ascii_case(kind(&r.rel_type)));
        if blocked(root) {
            return Err(format!("it refers to {}", kind(&root.rel_type)));
        }
        let mut parts = vec![];
        let mut bytes = 0usize;
        let mut local: HashSet<String> = HashSet::new();
        let mut queue = VecDeque::from([(root.target.clone(), 0usize)]);
        while let Some((name, depth)) = queue.pop_front() {
            let key = normalize(&name);
            if seen.contains(&key) || !local.insert(key.clone()) {
                continue;
            }
            if depth > MAX_CHAIN {
                return Err("its relationships are nested too deeply".into());
            }
            if parts.len() >= self.parts_left {
                return Err(format!("it has too many parts: no slot left for {name} ({} parts)", self.parts_left));
            }
            match self.pictures.get(&key) {
                Some(Some(picture)) => {
                    parts.push(picture.clone());
                    continue;
                }
                Some(None) => return Err(format!("{name} is damaged")),
                None => {}
            }
            let content_type = self.content_type(&name).ok_or_else(|| format!("{name} has no content type"))?;
            // Neither a damaged part nor one that doesn't fit may use up what the package allows to
            // be read: the sheets after this one still have to open.
            let left = self.budget.saturating_sub(bytes);
            let limit = MAX_KEPT_PART.min(u64::try_from(left).unwrap_or(u64::MAX));
            let data = match cx.pkg.read_optional_limited(&name, limit) {
                Ok(Some(d)) => d,
                Ok(None) => return Err(format!("{name} is missing")),
                Err(IoError::TooLarge(_)) if limit < MAX_KEPT_PART => {
                    return Err(format!("it is too large: {name} has more bytes than can still be kept (only {left} are left)"));
                }
                Err(e) => {
                    if matches!(e, IoError::Zip(_)) {
                        self.pictures.insert(key, None);
                    }
                    return Err(e.to_string());
                }
            };
            bytes = bytes.saturating_add(data.len());
            let rels = raw_rels(cx, &name)?;
            for r in rels.iter().filter(|r| names_part(r)) {
                if blocked(r) {
                    return Err(format!("it refers to {}", kind(&r.rel_type)));
                }
                queue.push_back((r.target.clone(), depth + 1));
            }
            let (dxfs, num_fmts) = if content_type == CT_PIVOT_TABLE || content_type == CT_PIVOT_CACHE_DEF {
                style_refs(cx, &data).ok_or_else(|| format!("{name} is damaged"))?
            } else {
                (vec![], vec![])
            };
            parts.push(PreservedPart { name, content_type, data: Arc::from(data), rels, dxfs, num_fmts });
        }
        self.budget = self.budget.saturating_sub(bytes);
        self.parts_left = self.parts_left.saturating_sub(parts.len());
        Ok(parts)
    }

    /// Has the pictures among `parts`, which are kept, at hand for the next sheet that shows them.
    fn share_pictures(&mut self, parts: &[PreservedPart]) {
        for p in parts.iter().filter(|p| is_picture(p)) {
            self.pictures.entry(normalize(&p.name)).or_insert_with(|| Some(p.clone()));
        }
    }

    /// Keeps a set of relationships (all or nothing) and the parts behind them.
    fn keep(&mut self, cx: &mut Ctx<'_>, p: &mut Preserved, roots: &[PreservedRel], seen: &mut HashSet<String>) -> Result<(), String> {
        self.keep_through(cx, p, roots, seen, &[])
    }

    /// [`Self::keep`] for roots whose graph may reach the rewritten kinds in `through`.
    fn keep_through(
        &mut self,
        cx: &mut Ctx<'_>,
        p: &mut Preserved,
        roots: &[PreservedRel],
        seen: &mut HashSet<String>,
        through: &[&str],
    ) -> Result<(), String> {
        let mut new_parts: Vec<PreservedPart> = vec![];
        let mut scratch = seen.clone();
        for r in roots {
            let parts = self.closure(cx, r, &scratch, through)?;
            scratch.extend(parts.iter().map(|q| normalize(&q.name)));
            new_parts.extend(parts);
        }
        *seen = scratch;
        self.share_pictures(&new_parts);
        p.parts.extend(new_parts);
        for r in roots {
            if !p.rels.iter().any(|x| x.id == r.id) {
                p.rels.push(r.clone());
            }
        }
        Ok(())
    }

    /// Package-root and workbook-level content, with original custom-property root intent and
    /// proof of a complete leaf, before filtering or graph retention can remove dependencies.
    ///
    /// `data_model` is the data model's declaration cut from the workbook text already read
    /// ([`crate::extlist::data_model_ext`]); keeping it must not read the part again.
    pub fn workbook(
        &mut self,
        cx: &mut Ctx<'_>,
        wb_part: &str,
        data_model: Option<&str>,
        wb_xml: &xml::El,
        file_to_model: &[Option<usize>],
        has_reference_syntax: bool,
    ) -> (Option<Arc<Preserved>>, SourceProperties) {
        let mut custom_properties =
            SourceProperties { roots: self.package_rels.as_ref().ok().map_or(PropertyRoots::Unknown, |source| source.custom_roots), leaf: false };
        // A surviving part with this declared type is independent evidence when the root
        // relationships could not identify its owner.
        if custom_properties.roots == PropertyRoots::Unknown
            && self.overrides.iter().any(|(name, ty)| ty == CUSTOM_PROPERTIES_CONTENT_TYPE && cx.pkg.has(name))
        {
            custom_properties.roots = PropertyRoots::IncompleteWithEvidence;
        }
        if !self.on {
            let wb_rels = raw_rels(cx, wb_part).unwrap_or_default();
            for (_, se) in chart_sheet_entries(wb_xml, &wb_rels, file_to_model) {
                cx.warn(format!("chart sheet \"{}\" was skipped and is not kept on save", se.attr("name").unwrap_or("")));
            }
            if self.strict {
                cx.warn("unmodelled content of a Strict Open XML workbook (custom XML, links, controls…) is not kept on save");
            }
            return (None, custom_properties);
        }
        let mut p = Preserved::default();
        let mut seen = HashSet::new();
        // Package root: custom document properties, ribbon customisation, task panes.
        if let Ok(root) = self.package_rels.clone() {
            for r in root.rels.iter().filter(|r| is_kind(r, PACKAGE_ROOTS)) {
                if custom_properties.roots == PropertyRoots::Complete(1) && !r.external && is_kind(r, &["custom-properties"]) {
                    custom_properties.leaf = raw_rels_with_intent(cx, &r.target, true).is_ok_and(|source| source.leaf);
                }
                let mut q = Preserved::default();
                match self.keep(cx, &mut q, std::slice::from_ref(r), &mut seen) {
                    Ok(()) => {
                        p.parts.extend(q.parts);
                        p.package_rels.extend(q.rels);
                    }
                    Err(why) => cx.warn(format!("{} was dropped: {why}", kind(&r.rel_type))),
                }
            }
        }
        let wb_rels = raw_rels(cx, wb_part).unwrap_or_default();
        for r in wb_rels.iter().filter(|r| is_kind(r, WORKBOOK_ROOTS)) {
            if let Err(why) = self.keep(cx, &mut p, std::slice::from_ref(r), &mut seen) {
                cx.warn(format!("{} part {} was dropped: {why}", kind(&r.rel_type), r.target));
                // The data model is kept on its own, connections or not: a save must not lose it,
                // and GridCraft refuses to write a package without a model it could not keep. A
                // dangling relationship names a part the package never held, so nothing was lost
                // there (`closure` fails it with "is missing") and no drop is recorded.
                if kind(&r.rel_type) == "powerPivotData" && cx.pkg.has(&r.target) {
                    self.model_dropped = true;
                    // Any keep failure counts, not only the per-part size limit: parts kept earlier
                    // can use up the byte budget or the part slots first, and the save must lose
                    // nothing either way.
                    self.dropped_model = Some(DroppedPart { name: r.target.clone(), size: cx.pkg.part_size(&r.target), reason: why });
                }
            }
        }
        // The Data Model part itself is kept with the workbook roots above, connections or not: a
        // save must never lose it. Its tables are still only usable through the workbook's
        // connections, so the warning says what is actually kept.
        for r in wb_rels.iter().filter(|r| !r.external && is_kind(r, DATA_MODEL_GRAPH)).take(1) {
            let kept = p.parts.iter().any(|part| normalize(&part.name) == normalize(&r.target));
            if kept {
                cx.warn("the workbook's Data Model is kept for saving as it is; it can't be viewed, edited or refreshed here");
            }
        }
        // Chart sheets: the sheet entry (name, state, position) plus the chart sheet part and the
        // drawing, chart, style and colour parts behind it.
        for (worksheets, se) in chart_sheet_entries(wb_xml, &wb_rels, file_to_model) {
            let name = se.attr("name").unwrap_or("").to_string();
            let Some(r) = se.attr("id").and_then(|id| wb_rels.iter().find(|r| r.id == id)) else { continue };
            match self.keep_through(cx, &mut p, std::slice::from_ref(r), &mut seen, CHART_SHEET_GRAPH) {
                Ok(()) => p.sheets.push(PreservedSheet {
                    name,
                    visibility: match se.attr("state") {
                        Some("hidden") => Visibility::Hidden,
                        Some("veryHidden") => Visibility::VeryHidden,
                        _ => Visibility::Visible,
                    },
                    rel_id: r.id.clone(),
                    before: worksheets,
                    sheet_id: se.attr_u32("sheetId").unwrap_or(0),
                }),
                Err(why) => cx.warn(format!("chart sheet \"{name}\" was dropped: {why}")),
            }
        }
        // Links to external workbooks: `[1]` in formulas is the position in <externalReferences>,
        // so they are kept all together or not at all.
        let ids: Vec<&str> =
            wb_xml.child("externalReferences").map(|e| e.kids("externalReference").filter_map(|x| x.attr("id")).collect()).unwrap_or_default();
        if !ids.is_empty() {
            let roots: Option<Vec<PreservedRel>> =
                ids.iter().map(|id| wb_rels.iter().find(|r| r.id == *id && is_kind(r, &["externalLink"])).cloned()).collect();
            let kept = match roots {
                Some(roots) => self.keep(cx, &mut p, &roots, &mut seen),
                None => Err("a link has no part".into()),
            };
            match kept {
                Ok(()) => {
                    let mut x = format!("<externalReferences xmlns:r=\"{NS_REL}\">");
                    for id in &ids {
                        let _ = write!(x, "<externalReference r:id=\"{}\"/>", esc_attr(id));
                    }
                    x.push_str("</externalReferences>");
                    p.elements.push(PreservedXml { slot: "externalReferences".into(), xml: x });
                    cx.warn("links to external workbooks were kept; they are not followed or refreshed");
                }
                Err(why) => cx.warn(format!("links to external workbooks were dropped: {why}")),
            }
        }
        self.keep_pivot_caches(cx, wb_xml, &wb_rels, &mut p, &mut seen);
        // Excel trusts the saved cell values only when both are present; without them it
        // recalculates everything on open, and links into closed workbooks come back as errors.
        if let Some(v) = wb_xml.child("fileVersion") {
            let mut x = String::from("<fileVersion");
            for k in FILE_VERSION_ATTRS {
                if let Some(a) = v.attr(k) {
                    let _ = write!(x, " {k}=\"{}\"", esc_attr(a));
                }
            }
            x.push_str("/>");
            p.elements.push(PreservedXml { slot: "fileVersion".into(), xml: x });
        }
        // calcFeatures and the self-contained extensions (x14/x15 workbookPr, Mac entries).
        crate::extlist::keep_workbook(cx, data_model, wb_xml.child("extLst"), has_reference_syntax, &mut p);
        ((!p.is_empty()).then(|| Arc::new(p)), custom_properties)
    }

    /// Keeps the original chart part, and the parts behind it, of each chart read into `sheet`
    /// from a chart part (`Ctx::chart_parts`), with the chart as read. A chart that can't be kept
    /// (missing or damaged part, size limits) is written from the model on save, as before.
    pub fn charts(&mut self, cx: &mut Ctx<'_>, sheet: &mut Sheet) {
        let read = std::mem::take(&mut cx.chart_parts);
        if !self.on || read.is_empty() {
            return;
        }
        let mut kept = vec![];
        for (id, part) in read {
            let Some(ch) = sheet.charts.iter().find(|c| c.id == id) else { continue };
            let root = PreservedRel { id: String::new(), rel_type: format!("{NS_REL}/chart"), target: part.clone(), external: false };
            if let Ok(parts) = self.closure(cx, &root, &HashSet::new(), CHART_GRAPH) {
                self.share_pictures(&parts);
                kept.push(PreservedChart { id, chart: unplaced(ch), part, parts });
            }
        }
        if !kept.is_empty() {
            let mut p = sheet.preserved.as_deref().cloned().unwrap_or_default();
            p.charts = kept;
            sheet.preserved = Some(Arc::new(p));
        }
    }

    /// Keeps the groups of each sheet's drawing, each whole or not at all, and says which. Called
    /// after everything else: a save can do without them, but not without the Data Model.
    pub fn groups(&mut self, cx: &mut Ctx<'_>, wb: &mut Workbook, drawings: Vec<(usize, DrawingGroups)>) {
        for (sheet, DrawingGroups { part, decls, found }) in drawings {
            let rels = raw_rels(cx, &part).unwrap_or_default();
            let mut by_id: HashMap<&str, &PreservedRel> = HashMap::new();
            for r in &rels {
                by_id.entry(r.id.as_str()).or_insert(r);
            }
            let (mut d, mut seen) = (Preserved::default(), HashSet::new());
            for (n, xml) in found {
                if self.on && xml.is_some_and(|x| self.group(cx, &mut d, &x, &decls, &by_id, &mut seen).is_ok()) {
                    cx.warn(format!("grouped shapes are not shown; they are kept for saving as XLSX ({part}, object {n})"));
                } else {
                    cx.warn(format!("grouped shapes are not supported and were skipped ({part}, object {n})"));
                }
            }
            if !d.is_empty()
                && let Some(sheet) = wb.sheet_mut(sheet)
            {
                let mut p = sheet.preserved.as_deref().cloned().unwrap_or_default();
                p.drawing = Some(Box::new(d));
                sheet.preserved = Some(Arc::new(p));
            }
        }
    }

    /// Keeps `child` of a drawing's root and the parts it refers to through `rels`. An error
    /// leaves `d` and the allowance as they were.
    fn group(
        &mut self,
        cx: &mut Ctx<'_>,
        d: &mut Preserved,
        child: &str,
        decls: &[(String, String)],
        rels: &HashMap<&str, &PreservedRel>,
        seen: &mut HashSet<String>,
    ) -> Result<(), String> {
        let size = decls.iter().fold(child.len(), |n, (k, v)| n.saturating_add(k.len() + v.len()));
        if size > MAX_FRAGMENT {
            return Err("it is too large".into());
        }
        let xml = cut_group(child, decls)?;
        let mut roots: Vec<PreservedRel> = vec![];
        let mut ids = HashSet::new();
        map_rel_ids(&xml, &mut |id| {
            // An empty id is an action without a target.
            if !id.is_empty() && ids.insert(id.to_string()) {
                roots.push((*rels.get(id)?).clone());
            }
            Some(id.to_string())
        })
        .ok_or("it refers to a missing relationship")?;
        // Each group takes a part slot too, so the number of them is bounded. Its parts get what
        // is left then.
        let before = (self.budget, self.parts_left);
        let left = before.0.checked_sub(xml.len()).zip(before.1.checked_sub(1));
        (self.budget, self.parts_left) = left.ok_or("it is too large")?;
        if let Err(why) = self.keep_through(cx, d, &roots, seen, CHART_GRAPH) {
            (self.budget, self.parts_left) = before;
            return Err(why);
        }
        d.elements.push(PreservedXml { slot: "group".into(), xml });
        Ok(())
    }

    /// The caches of the kept PivotTables, each with its `<pivotCache>` entry (original `cacheId`
    /// and relationship id).
    fn keep_pivot_caches(&mut self, cx: &mut Ctx<'_>, wb_xml: &xml::El, wb_rels: &[PreservedRel], p: &mut Preserved, seen: &mut HashSet<String>) {
        let caches = std::mem::take(&mut self.pivot_caches);
        // A cache names its connection by id in the kept connections part, and a Data Model cache
        // reads the kept model: without them Excel refuses the file or can't refresh it.
        let connections = p.rels.iter().any(|r| is_kind(r, &["connections"]));
        let model = p.rels.iter().any(|r| is_kind(r, DATA_MODEL_GRAPH));
        let (mut no_connections, mut no_model) = (0usize, 0usize);
        for (cache, source) in &caches {
            match source {
                KeptSource::Connection | KeptSource::DataModel if !connections => {
                    no_connections += 1;
                    continue;
                }
                // A workbook written without the model part still carries its PivotTable: GridCraft
                // writes that shape when the caller has no model bytes, and dropping it on the next
                // save would lose the user's pivot. Only a model the package held and the keep budget
                // refused makes the cache unusable — the recorded drop, whatever the part's name, not
                // a lookup of `xl/model/item.data`: a package whose model is `xl/model/custom.data`
                // would otherwise keep the cache and expose a pivot whose model is gone. A package
                // that never held a model records no drop, so its cache stays.
                KeptSource::DataModel if !model && self.model_dropped => {
                    no_model += 1;
                    continue;
                }
                _ => {}
            }
            let entry = wb_xml.child("pivotCaches").into_iter().flat_map(|c| c.kids("pivotCache")).find_map(|c| {
                let id = c.attr_u32("cacheId")?;
                let r = wb_rels.iter().find(|r| Some(r.id.as_str()) == c.attr("id") && !r.external && is_kind(r, &["pivotCacheDefinition"]))?;
                (normalize(&r.target) == normalize(cache)).then(|| (id, r.clone()))
            });
            let Some((id, r)) = entry else {
                cx.warn(format!(
                    "the cache {cache} of a PivotTable on {} is not in the workbook's list; the PivotTable was dropped",
                    source.describe()
                ));
                continue;
            };
            match self.keep_through(cx, p, std::slice::from_ref(&r), seen, PIVOT_CACHE_GRAPH) {
                Ok(()) => p.elements.push(PreservedXml {
                    slot: "pivotCache".into(),
                    xml: format!("<pivotCache xmlns:r=\"{NS_REL}\" cacheId=\"{id}\" r:id=\"{}\"/>", esc_attr(&r.id)),
                }),
                Err(why) => cx.warn(format!("the cache of a PivotTable on {} was dropped with its PivotTables: {why}", source.describe())),
            }
        }
        if no_connections > 0 {
            cx.warn(format!(
                "{no_connections} PivotTable cache(s) on a data connection or the Data Model were dropped with their PivotTables (kept as plain cells): the workbook's data connections were not kept"
            ));
        }
        if no_model > 0 {
            cx.warn(format!(
                "{no_model} PivotTable cache(s) on the workbook's Data Model were dropped with their PivotTables (kept as plain cells): the Data Model was not kept"
            ));
        }
    }

    /// Sheet-level content of the sheet part `part`; `pivots` are its PivotTables whose source is
    /// in another workbook. `controls` says which form controls the
    /// sheet reader modelled (their VML shapes are left out of the kept content) and whether the
    /// VML drawing holds others that only it lists.
    pub fn sheet(
        &mut self,
        cx: &mut Ctx<'_>,
        part: &str,
        name: &str,
        pivots: &[ExternalPivot],
        controls: &crate::controls::ReadControls,
    ) -> Option<Arc<Preserved>> {
        if !self.on {
            if !pivots.is_empty() {
                cx.warn(format!(
                    "sheet \"{name}\": PivotTables on another workbook, a data connection or the Data Model are not kept on save in this file"
                ));
            }
            return None;
        }
        let rels = match raw_rels(cx, part) {
            Ok(r) => r,
            Err(e) => {
                cx.warn(format!("sheet \"{name}\": relationships could not be read ({e}); unmodelled content was dropped"));
                return None;
            }
        };
        let mut p = Preserved::default();
        let mut seen = HashSet::new();
        for r in rels.iter().filter(|r| is_kind(r, SHEET_ROOTS)) {
            if let Err(why) = self.keep(cx, &mut p, std::slice::from_ref(r), &mut seen) {
                cx.warn(format!("sheet \"{name}\": {} was dropped: {why}", kind(&r.rel_type)));
            }
        }
        // Notes have one VML drawing per sheet; another one holds the header and footer pictures.
        let vml_drawings = rels.iter().filter(|r| is_kind(r, &["vmlDrawing"])).count();
        let notes = rels.iter().filter(|r| is_kind(r, &["comments"])).count();
        if rels.iter().any(|r| is_kind(r, SHEET_ELEMENT_KINDS)) || vml_drawings > notes || controls.vml_only_unmodelled {
            self.sheet_elements(cx, part, name, &rels, &mut p, &mut seen, controls);
        }
        for ep in pivots {
            let Some(r) = rels.iter().find(|r| r.id == ep.rel_id && !r.external && is_kind(r, &["pivotTable"])) else { continue };
            // The cache is kept with the workbook, not followed from here.
            let mut scoped = seen.clone();
            scoped.insert(normalize(&ep.cache_part));
            match self.keep_through(cx, &mut p, std::slice::from_ref(r), &mut scoped, PIVOT_TABLE_GRAPH) {
                Ok(()) => {
                    scoped.remove(&normalize(&ep.cache_part));
                    seen = scoped;
                    if !self.pivot_caches.iter().any(|(c, _)| normalize(c) == normalize(&ep.cache_part)) {
                        self.pivot_caches.push((ep.cache_part.clone(), ep.source));
                    }
                }
                Err(why) => cx.warn(format!("sheet \"{name}\": a PivotTable on {} was dropped: {why}", ep.source.describe())),
            }
        }
        (!p.is_empty()).then(|| Arc::new(p))
    }

    #[allow(clippy::too_many_arguments)]
    fn sheet_elements(
        &mut self,
        cx: &mut Ctx<'_>,
        part: &str,
        name: &str,
        rels: &[PreservedRel],
        p: &mut Preserved,
        seen: &mut HashSet<String>,
        controls: &crate::controls::ReadControls,
    ) {
        let read_controls = &controls.modelled;
        let scan = match cx.pkg.read(part) {
            Ok(Some(bytes)) => scan_sheet(&bytes),
            _ => None,
        };
        let Some(scan) = scan else {
            cx.warn(format!("sheet \"{name}\": controls and embedded objects could not be read and were dropped"));
            return;
        };
        // Printer settings (a binary part per sheet) hang off <pageSetup r:id>.
        if let Some(id) = scan.page_setup.as_deref()
            && let Some(r) = rels.iter().find(|r| r.id == id && is_kind(r, &["printerSettings"]))
        {
            match self.keep(cx, p, std::slice::from_ref(r), seen) {
                Ok(()) => p.elements.push(PreservedXml { slot: "pageSetup".into(), xml: r.id.clone() }),
                Err(why) => cx.warn(format!("sheet \"{name}\": printer settings were dropped: {why}")),
            }
        }
        // Header and footer pictures (`&G`): a VML drawing of their own and the images it shows,
        // kept byte for byte (GridCraft writes the header text, not the pictures).
        if let Some(id) = scan.legacy_drawing_hf.as_deref()
            && scan.legacy_drawing.as_deref() != Some(id)
            && let Some(r) = rels.iter().find(|r| r.id == id && is_kind(r, &["vmlDrawing"]))
        {
            match self.keep_through(cx, p, std::slice::from_ref(r), seen, &["vmlDrawing"]) {
                Ok(()) => {
                    let xml = format!("<legacyDrawingHF xmlns:r=\"{NS_REL}\" r:id=\"{}\"/>", esc_attr(&r.id));
                    p.elements.push(PreservedXml { slot: "legacyDrawingHF".into(), xml });
                    cx.warn(format!("sheet \"{name}\": pictures in the header and footer are not shown; they are kept for saving"));
                }
                Err(why) => cx.warn(format!("sheet \"{name}\": header and footer pictures were dropped: {why}")),
            }
        }
        // Form controls the sheet reader modelled are written from the model; the others stay.
        let mut frags: Vec<(String, String)> = scan
            .fragments
            .into_iter()
            .filter_map(|(slot, x)| if slot == "controls" { without_controls(&x, read_controls).map(|x| (slot, x)) } else { Some((slot, x)) })
            .collect();
        // Controls and OLE objects are drawn from shapes in the legacy VML drawing. Controls only
        // the drawing lists need it too, whether or not a `<controls>` element is left.
        if frags.iter().any(|(slot, _)| slot != "picture") || controls.vml_only_unmodelled {
            match self.vml(cx, rels, scan.legacy_drawing.as_deref(), seen, read_controls) {
                Ok((vml, parts)) => {
                    p.parts.extend(parts);
                    p.vml = Some(vml);
                }
                Err(why) => {
                    cx.warn(format!("sheet \"{name}\": controls and embedded objects were dropped: {why}"));
                    frags.retain(|(slot, _)| slot == "picture");
                }
            }
        }
        for (slot, x) in frags {
            let mut ids = vec![];
            let ok = map_rel_ids(&x, &mut |id| {
                ids.push(id.to_string());
                Some(id.to_string())
            })
            .is_some();
            let roots: Option<Vec<PreservedRel>> = ids.iter().map(|id| rels.iter().find(|r| r.id == *id).cloned()).collect();
            let kept = match (ok, roots) {
                (true, Some(roots)) => self.keep(cx, p, &roots, seen),
                (false, _) => Err("its XML is damaged".into()),
                (_, None) => Err("it refers to a missing relationship".into()),
            };
            match kept {
                Ok(()) => p.elements.push(PreservedXml { slot, xml: x }),
                Err(why) => cx.warn(format!("sheet \"{name}\": {slot} were dropped: {why}")),
            }
        }
        if p.elements.iter().any(|e| e.slot == "oleObjects" || e.slot == "controls") || (controls.vml_only_unmodelled && p.vml.is_some()) {
            cx.warn(format!("sheet \"{name}\": embedded objects and form controls are not shown; they are kept for saving"));
        } else {
            p.vml = None;
        }
    }

    /// The sheet's VML drawing without its notes and the form controls read into the model
    /// (GridCraft writes those), and the parts its shapes refer to (preview images).
    fn vml(
        &mut self,
        cx: &mut Ctx<'_>,
        rels: &[PreservedRel],
        rid: Option<&str>,
        seen: &mut HashSet<String>,
        read_controls: &HashSet<u64>,
    ) -> Result<(PreservedPart, Vec<PreservedPart>), String> {
        let rel = rid.and_then(|id| rels.iter().find(|r| r.id == id && !r.external)).ok_or("the sheet has no VML drawing")?;
        // Charged to the kept total like any other part: many sheets can point at one highly
        // compressed VML drawing, and each keeps its own copy.
        if self.budget == 0 {
            return Err("it is too large".into());
        }
        let limit = MAX_META.min(u64::try_from(self.budget).unwrap_or(u64::MAX));
        let data = match cx.pkg.read_limited(&rel.target, limit) {
            Ok(Some(d)) => d,
            Ok(None) => return Err(format!("{} is missing", rel.target)),
            Err(IoError::TooLarge(_)) => return Err("it is too large".into()),
            Err(e) => return Err(e.to_string()),
        };
        self.budget = self.budget.saturating_sub(data.len());
        let text = String::from_utf8(data).map_err(|_| "the VML drawing is not UTF-8".to_string())?;
        let text = strip_shapes(&text, read_controls);
        let vrels = raw_rels(cx, &rel.target)?;
        let mut q = Preserved::default();
        let roots: Vec<PreservedRel> = vrels.iter().filter(|r| !r.external).cloned().collect();
        self.keep(cx, &mut q, &roots, seen)?;
        let vml = PreservedPart {
            name: rel.target.clone(),
            content_type: CT_VML.into(),
            data: Arc::from(text.into_bytes()),
            rels: vrels,
            ..Default::default()
        };
        Ok((vml, q.parts))
    }
}

/// Attribute values of `local` (any prefix) in an XML part, in document order. `None` when the
/// XML is damaged.
fn attr_values(data: &[u8], local: &[&[u8]], mut f: impl FnMut(&[u8], &str)) -> Option<()> {
    let text = xml::to_utf8(data);
    let mut reader = Reader::from_reader(text.as_ref());
    let mut buf = vec![];
    loop {
        match reader.read_event_into(&mut buf).ok()? {
            Event::Eof => return Some(()),
            Event::Start(e) | Event::Empty(e) => {
                for a in e.attributes().with_checks(false) {
                    let a = a.ok()?;
                    let k = a.key.local_name();
                    if let Some(name) = local.iter().find(|n| **n == k.as_ref().as_bytes()) {
                        f(name, &a.value);
                    }
                }
            }
            _ => {}
        }
        buf.clear();
    }
}

/// The differential formats (`dxfId`) and custom number formats (`numFmtId`) of the source
/// styles part a kept PivotTable or pivot cache refers to. `None` when its XML is damaged.
type StyleRefs = (Vec<(u32, gridcraft_model::Style)>, Vec<(u32, String)>);
fn style_refs(cx: &Ctx<'_>, data: &[u8]) -> Option<StyleRefs> {
    let mut dxfs: Vec<(u32, gridcraft_model::Style)> = vec![];
    let mut fmts: Vec<(u32, String)> = vec![];
    // Membership sets: a crafted part can name many distinct ids, so scanning the vectors would be quadratic.
    let (mut seen_dxfs, mut seen_fmts) = (HashSet::new(), HashSet::new());
    attr_values(data, &[b"dxfId", b"numFmtId"], |name, v| {
        let Ok(id) = v.trim().parse::<u32>() else { return };
        if name == b"dxfId" {
            if let Some(s) = cx.dxfs.get(id as usize)
                && seen_dxfs.insert(id)
            {
                dxfs.push((id, s.clone()));
            }
        } else if let Some(code) = cx.num_fmts.get(&id)
            && seen_fmts.insert(id)
        {
            fmts.push((id, code.clone()));
        }
    })?;
    Some((dxfs, fmts))
}

/// What a sheet part holds for pass-through.
struct SheetScan {
    /// (slot, XML with the namespace declarations it needs).
    fragments: Vec<(String, String)>,
    legacy_drawing: Option<String>,
    /// The relationship id on `<legacyDrawingHF>` (header and footer pictures).
    legacy_drawing_hf: Option<String>,
    /// The relationship id on `<pageSetup>` (printer settings).
    page_setup: Option<String>,
}

/// Finds the sheet's `<picture>`, `<oleObjects>`, `<controls>` (also inside
/// `<mc:AlternateContent>`) and the `<legacyDrawing>` and `<legacyDrawingHF>` ids. `None` when the XML is damaged.
fn scan_sheet(bytes: &[u8]) -> Option<SheetScan> {
    let data = xml::to_utf8(bytes);
    let text = std::str::from_utf8(&data).ok()?;
    let mut reader = Reader::from_str(text);
    let mut decls: Vec<(String, String)> = vec![];
    let mut out = SheetScan { fragments: vec![], legacy_drawing: None, legacy_drawing_hf: None, page_setup: None };
    let mut in_root = false;
    loop {
        let start = usize::try_from(reader.buffer_position()).ok()?;
        match reader.read_event().ok()? {
            Event::Eof => break,
            Event::Start(e) if !in_root => {
                in_root = true;
                for a in e.attributes().with_checks(false).flatten() {
                    if a.key.as_ref().starts_with("xmlns:") && !a.value.contains('"') {
                        decls.push((a.key.as_ref().to_string(), a.value.to_string()));
                    }
                }
            }
            Event::Start(e) => {
                let local = e.local_name().as_ref().to_string();
                match local.as_str() {
                    "pageSetup" => out.page_setup = rel_id_attr(&e),
                    "legacyDrawing" => out.legacy_drawing = rel_id_attr(&e),
                    "legacyDrawingHF" => out.legacy_drawing_hf = rel_id_attr(&e),
                    _ => {}
                }
                reader.read_to_end(e.name()).ok()?;
                let end = usize::try_from(reader.buffer_position()).ok()?;
                let wanted = matches!(local.as_str(), "picture" | "oleObjects" | "controls" | "AlternateContent");
                if wanted && end.saturating_sub(start) <= MAX_FRAGMENT {
                    let frag = text.get(start..end)?;
                    push_fragment(&mut out, frag, &local, &decls);
                }
            }
            Event::Empty(e) if in_root => {
                let local = e.local_name().as_ref().to_string();
                if local == "legacyDrawing" || local == "legacyDrawingHF" || local == "pageSetup" {
                    let id = rel_id_attr(&e);
                    match local.as_str() {
                        "pageSetup" => out.page_setup = id,
                        "legacyDrawing" => out.legacy_drawing = id,
                        _ => out.legacy_drawing_hf = id,
                    }
                } else if local == "picture"
                    && let Some(frag) = text.get(start..usize::try_from(reader.buffer_position()).ok()?)
                {
                    push_fragment(&mut out, frag, &local, &decls);
                }
            }
            Event::End(_) => break,
            _ => {}
        }
    }
    Some(out)
}

/// The `r:id` of an element (an `id` attribute with a namespace prefix).
fn rel_id_attr(e: &BytesStart<'_>) -> Option<String> {
    e.attributes().with_checks(false).flatten().find(|a| a.key.local_name().as_ref() == "id" && a.key.prefix().is_some()).map(|a| a.value.to_string())
}

fn push_fragment(out: &mut SheetScan, frag: &str, local: &str, decls: &[(String, String)]) {
    let frag = with_decls(frag, decls);
    let slot = if local == "AlternateContent" {
        // The kept element is the one the first choice holds.
        let Ok(el) = xml::parse(frag.as_bytes()) else { return };
        match el.child("Choice").and_then(|c| c.children.first()) {
            Some(c) => c.name.clone(),
            None => return,
        }
    } else {
        local.to_string()
    };
    if SHEET_SLOTS.contains(&slot.as_str()) && !out.fragments.iter().any(|(s, _)| *s == slot) {
        out.fragments.push((slot, frag));
    }
}

/// The attributes a drawing's root holds for its children, and the text of each child.
type DrawingChildren<'a> = (Vec<(String, String)>, Vec<&'a str>);

/// The attributes of a drawing's root that hold for its children (the namespace declarations and
/// the markup-compatibility lists) and the text of each child element, in order. `None` when the
/// XML is damaged or has a document type, whose entities a fragment would lose.
fn drawing_children(text: &str) -> Option<DrawingChildren<'_>> {
    let mut reader = Reader::from_str(text);
    let (mut decls, mut children, mut in_root) = (vec![], vec![], false);
    loop {
        let start = usize::try_from(reader.buffer_position()).ok()?;
        match reader.read_event().ok()? {
            Event::Start(e) if !in_root => {
                in_root = true;
                for a in e.attributes().with_checks(false).flatten() {
                    let scoped = a.key.as_ref().starts_with("xmlns") || matches!(a.key.local_name().as_ref(), "Ignorable" | "ProcessContent");
                    if scoped && !a.value.contains('"') {
                        decls.push((a.key.as_ref().to_string(), a.value.to_string()));
                    }
                }
            }
            Event::Start(e) => {
                reader.read_to_end(e.name()).ok()?;
                children.push(text.get(start..usize::try_from(reader.buffer_position()).ok()?)?);
            }
            Event::Empty(_) if in_root => children.push(text.get(start..usize::try_from(reader.buffer_position()).ok()?)?),
            Event::End(_) => return Some((decls, children)),
            Event::DocType(_) | Event::Eof => return None,
            _ => {}
        }
    }
}

/// `child` of a drawing's root as XML that stands on its own, with those of the root's attributes
/// `decls` it needs. Only those: what a save declares on the root must not pile up on the groups.
fn cut_group(child: &str, decls: &[(String, String)]) -> Result<String, String> {
    let (scopes, lists): (Vec<_>, Vec<_>) = decls.iter().cloned().partition(|(k, _)| k.starts_with("xmlns"));
    let xml = with_decls(child, &lists);
    let missing = undeclared(&xml).ok_or("its XML is damaged")?;
    let needed: Vec<_> = scopes.into_iter().filter(|(k, _)| k.strip_prefix("xmlns:").is_none_or(|p| missing.contains(p))).collect();
    let xml = with_decls(&xml, &needed);
    let tree = strict_relationships().parse(xml.as_bytes()).map_err(|e| e.to_string())?;
    if !undeclared(&xml).is_some_and(|missing| missing.is_empty()) {
        return Err("a namespace prefix has no declaration".into());
    }
    if tree.descendants().any(|e| GROUP_TIES.contains(&e.local())) {
        return Err("it belongs to content that is rewritten".into());
    }
    Ok(xml)
}

/// The namespace prefixes `x` uses without declaring them. `None` when the XML is damaged.
fn undeclared(x: &str) -> Option<HashSet<String>> {
    let mut reader = NsReader::from_str(x);
    let mut out = HashSet::new();
    loop {
        let e = match reader.read_event().ok()? {
            Event::Eof => return Some(out),
            Event::Start(e) | Event::Empty(e) => e,
            _ => continue,
        };
        let scope = reader.resolver();
        let mut note = |r: ResolveResult<'_>| {
            if let ResolveResult::Unknown(p) = r {
                out.insert(p);
            }
        };
        note(scope.resolve_element(e.name()).0);
        for a in e.attributes().with_checks(false) {
            let a = a.ok()?;
            note(scope.resolve_attribute(a.key).0);
            // The value is a list of prefixes, or of names with one.
            if matches!(a.key.local_name().as_ref(), "Requires" | "Ignorable" | "ProcessContent") {
                a.value.split_whitespace().for_each(|p| note(scope.resolve_attribute(QName(&format!("{p}:"))).0));
            }
        }
    }
}

/// Adds the root's attributes (namespace declarations) a fragment doesn't have itself.
fn with_decls(frag: &str, decls: &[(String, String)]) -> String {
    let Some(name_end) = frag.char_indices().skip(1).find(|(_, c)| c.is_whitespace() || *c == '/' || *c == '>').map(|(i, _)| i) else {
        return frag.to_string();
    };
    let head = frag.get(..frag.find('>').unwrap_or(frag.len())).unwrap_or("");
    let mut add = String::new();
    for (k, v) in decls {
        if !head.contains(&format!("{k}=")) {
            let _ = write!(add, " {k}=\"{v}\"");
        }
    }
    format!("{}{add}{}", frag.get(..name_end).unwrap_or(""), frag.get(name_end..).unwrap_or(""))
}

/// Byte ranges of the `<v:shape …>…</v:shape>` (or self-closed) elements in VML text.
fn shape_spans(vml: &str) -> Vec<(usize, usize)> {
    let mut spans = vec![];
    let mut from = 0;
    while let Some(i) = vml.get(from..).and_then(|s| s.find("<v:shape")).map(|i| i + from) {
        let after = i + "<v:shape".len();
        let is_shape = vml.get(after..).and_then(|s| s.chars().next()).is_some_and(|c| c.is_whitespace() || c == '>' || c == '/');
        if !is_shape {
            from = after;
            continue;
        }
        let Some(tag_end) = vml.get(i..).and_then(|s| s.find('>')).map(|j| i + j + 1) else { break };
        let end = if vml.get(..tag_end).is_some_and(|t| t.ends_with("/>")) {
            tag_end
        } else {
            match vml.get(tag_end..).and_then(|s| s.find("</v:shape>")) {
                Some(j) => tag_end + j + "</v:shape>".len(),
                None => break,
            }
        };
        spans.push((i, end));
        from = end;
    }
    spans
}

/// VML without its note shapes and the shapes numbered in `drop`, each judged as the control
/// reader judges it, from the shape's own tags and never from text elsewhere in it: a note by its
/// client data's `ObjectType` ([`crate::controls::is_note_data`]), its number from its `id`, else
/// its `o:spid` ([`crate::controls::number_of`]). Each tag is read on its own ([`xml::first_start`]),
/// so a caption's unclosed `<br>` doesn't hide the client data after it. A shape with no number
/// that isn't a note is kept.
fn strip_shapes(vml: &str, drop: &HashSet<u64>) -> String {
    let mut out = String::with_capacity(vml.len());
    let mut last = 0;
    for (a, b) in shape_spans(vml) {
        let shape = vml.get(a..b).unwrap_or("").as_bytes();
        let note = xml::first_start(shape, "ClientData").is_some_and(|d| crate::controls::is_note_data(&d));
        let numbered = xml::first_start(shape, "shape").and_then(|s| crate::controls::number_of(&s)).is_some_and(|n| drop.contains(&n));
        if note || numbered {
            out.push_str(vml.get(last..a).unwrap_or(""));
            last = b;
        }
    }
    out.push_str(vml.get(last..).unwrap_or(""));
    out
}

/// Shape numbers (`_x0000_s1025` → 1025) used in VML text.
fn shape_numbers(vml: &str) -> Vec<u64> {
    vml.match_indices("_x0000_s")
        .filter_map(|(i, m)| {
            let digits: String = vml.get(i + m.len()..)?.chars().take_while(char::is_ascii_digit).take(18).collect();
            digits.parse().ok()
        })
        .collect()
}

/// The highest shape block VML text claims in `<o:idmap data>` or uses in a shape id.
pub(super) fn vml_block_max(vml: &str) -> u64 {
    let used = shape_numbers(vml).into_iter().max().unwrap_or(0) / 1024;
    let claimed = vml
        .find("<o:idmap")
        .and_then(|i| vml.get(i..)?.find("data=\"").map(|d| i + d + "data=\"".len()))
        .and_then(|d| Some((d, d + vml.get(d..)?.find('"')?)))
        .and_then(|(d, e)| vml.get(d..e))
        .map(|list| list.split(',').filter_map(|b| b.trim().parse::<u64>().ok()).max().unwrap_or(0))
        .unwrap_or(0);
    used.max(claimed)
}

/// The first shape block free in kept VML: GridCraft's own shapes (notes, then form controls) are
/// numbered from `block * 1024 + 1` when they join it ([`merge_vml`]).
pub(super) fn first_free_block(kept: &str) -> u64 {
    shape_numbers(kept).into_iter().max().unwrap_or(0) / 1024 + 1
}

/// Kept VML (controls, OLE objects) plus GridCraft's note and form control shapes: ours get ids
/// in fresh shape blocks so they can't collide with the kept shapes the sheet XML refers to.
pub(super) fn merge_vml(kept: &str, ours: &str) -> String {
    let Some(close) = kept.rfind("</xml>") else { return ours.to_string() };
    let block = first_free_block(kept);
    let mut add = String::new();
    // Our shape types (notes, form controls) that the kept drawing doesn't define.
    let mut from = 0;
    while let Some(i) = ours.get(from..).and_then(|s| s.find("<v:shapetype")).map(|i| i + from) {
        let Some(j) = ours.get(i..).and_then(|s| s.find("</v:shapetype>")).map(|j| i + j + "</v:shapetype>".len()) else { break };
        let ty = ours.get(i..j).unwrap_or("");
        let id = attr_value(ty, "id").unwrap_or("");
        if !id.is_empty() && !kept.contains(&format!("id=\"{id}\"")) && !kept.contains(&format!("id='{id}'")) {
            add.push_str(ty);
        }
        from = j;
    }
    let spans = shape_spans(ours);
    let blocks = (spans.len() as u64 + 1).div_ceil(1024).max(1);
    for (k, (a, b)) in spans.into_iter().enumerate() {
        let shape = ours.get(a..b).unwrap_or("");
        let id = block.saturating_mul(1024).saturating_add(1 + k as u64);
        match (shape.find("id=\"_x0000_s"), shape.find("id=\"_x0000_s").and_then(|i| shape.get(i + 4..)?.find('"').map(|j| i + 4 + j))) {
            (Some(i), Some(j)) => {
                let _ = write!(add, "{}id=\"_x0000_s{id}\"{}", shape.get(..i).unwrap_or(""), shape.get(j + 1..).unwrap_or(""));
            }
            _ => add.push_str(shape),
        }
    }
    let mut head = kept.get(..close).unwrap_or("").to_string();
    // Claim the blocks in the drawing's id map.
    if let Some(i) = head.find("<o:idmap")
        && let Some(d) = head.get(i..).and_then(|s| s.find("data=\"")).map(|d| i + d + "data=\"".len())
        && let Some(e) = head.get(d..).and_then(|s| s.find('"')).map(|e| d + e)
    {
        let claimed: String = (block..block.saturating_add(blocks)).map(|b| format!(",{b}")).collect();
        head.insert_str(e, &claimed);
    }
    format!("{head}{add}{}", kept.get(close..).unwrap_or(""))
}

/// The value of the first attribute `name` in XML text `x`, in either quote style (`name="v"` or
/// `name='v'`), when it has one. The name must start a token (`id` is not the end of `spid`).
fn attr_value<'a>(x: &'a str, name: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some(i) = x.get(from..)?.find(name).map(|i| i + from) {
        from = i + name.len();
        let starts_token = x.get(..i).is_some_and(|before| before.ends_with(|c: char| c.is_whitespace() || c == '<'));
        let Some(rest) = x.get(from..).map(str::trim_start).and_then(|r| r.strip_prefix('=')).map(str::trim_start) else { continue };
        if !starts_token {
            continue;
        }
        if let Some(q) = rest.chars().next().filter(|q| *q == '"' || *q == '\'') {
            let body = rest.get(q.len_utf8()..)?;
            return body.find(q).and_then(|e| body.get(..e));
        }
    }
    None
}

/// A kept `<controls>` fragment without the controls whose `shapeId` is in `drop` (they are
/// written from the model): a bare `<control>` child goes when it is one of them, and within an
/// `mc:AlternateContent` child only those controls go, in each of its branches, the wrapper
/// staying while a control remains. `None` when nothing is left. A fragment that doesn't parse
/// is returned unchanged.
fn without_controls(frag: &str, drop: &HashSet<u64>) -> Option<String> {
    if drop.is_empty() {
        return Some(frag.to_string());
    }
    let mut reader = Reader::from_str(frag);
    let mut out = String::with_capacity(frag.len());
    let (mut last, mut left, mut inside) = (0usize, 0usize, false);
    loop {
        let Ok(start) = usize::try_from(reader.buffer_position()) else { return Some(frag.to_string()) };
        let ev = match reader.read_event() {
            Ok(ev) => ev,
            Err(_) => return Some(frag.to_string()),
        };
        let child = match ev {
            Event::Eof => break,
            Event::Start(e) if e.local_name().as_ref() == "controls" => {
                inside = true;
                continue;
            }
            Event::End(e) if e.local_name().as_ref() == "controls" => {
                inside = false;
                continue;
            }
            Event::Start(e) if inside => {
                if reader.read_to_end(e.name()).is_err() {
                    return Some(frag.to_string());
                }
                true
            }
            Event::Empty(_) if inside => true,
            _ => false,
        };
        if !child {
            continue;
        }
        let Ok(end) = usize::try_from(reader.buffer_position()) else { return Some(frag.to_string()) };
        let text = frag.get(start..end).unwrap_or("");
        let Some((kept, controls, dropped)) = controls_kept(text, drop) else { return Some(frag.to_string()) };
        if dropped == 0 {
            // Nothing of ours in it: the child stays as it is.
            left += 1;
        } else {
            out.push_str(frag.get(last..start).unwrap_or(""));
            if controls > 0 {
                out.push_str(&kept);
                left += 1;
            }
            last = end;
        }
    }
    out.push_str(frag.get(last..).unwrap_or(""));
    (left > 0).then_some(out)
}

/// One child of a `<controls>` element with the `<control>` elements numbered in `drop` taken
/// out, wherever they are in it (a bare control, or the Choice and Fallback branches of an
/// `mc:AlternateContent`), as (the text, the controls that remain, the controls taken out). The
/// `shapeId` is read as the control reader reads it (an attribute, in either quote style). `None`
/// when the child doesn't parse.
fn controls_kept(child: &str, drop: &HashSet<u64>) -> Option<(String, usize, usize)> {
    let mut reader = Reader::from_str(child);
    let mut out = String::with_capacity(child.len());
    let (mut last, mut kept, mut dropped) = (0usize, 0usize, 0usize);
    loop {
        let start = usize::try_from(reader.buffer_position()).ok()?;
        let (e, has_end) = match reader.read_event().ok()? {
            Event::Eof => break,
            Event::Start(e) => (e, true),
            Event::Empty(e) => (e, false),
            _ => continue,
        };
        if e.local_name().as_ref() != "control" {
            // A wrapper or a branch: its controls are the events that follow.
            continue;
        }
        let number = e.try_get_attribute("shapeId").ok().flatten().and_then(|a| crate::controls::shape_number(&a.value));
        if has_end {
            reader.read_to_end(e.name()).ok()?;
        }
        let end = usize::try_from(reader.buffer_position()).ok()?;
        if number.is_some_and(|n| drop.contains(&n)) {
            out.push_str(child.get(last..start)?);
            last = end;
            dropped += 1;
        } else {
            kept += 1;
        }
    }
    out.push_str(child.get(last..)?);
    Some((out, kept, dropped))
}

/// Rewrites relationship-id attributes (`r:id`, `r:embed`…: any attribute in the relationships
/// namespace) of an XML fragment through `map`. `None` when the fragment is damaged or `map` has
/// no id for one of them.
pub fn map_rel_ids(x: &str, map: &mut dyn FnMut(&str) -> Option<String>) -> Option<String> {
    let mut reader = NsReader::from_str(x);
    let mut writer = Writer::new(Vec::with_capacity(x.len()));
    let mut depth = 0usize;
    loop {
        match reader.read_event().ok()? {
            Event::Eof => break,
            Event::Start(e) => {
                depth += 1;
                if depth > MAX_FRAGMENT_DEPTH {
                    return None;
                }
                let e = map_start(&e, reader.resolver(), map)?;
                writer.write_event(Event::Start(e)).ok()?;
            }
            Event::Empty(e) => {
                let e = map_start(&e, reader.resolver(), map)?;
                writer.write_event(Event::Empty(e)).ok()?;
            }
            Event::End(e) => {
                depth = depth.saturating_sub(1);
                writer.write_event(Event::End(e)).ok()?;
            }
            ev => writer.write_event(ev).ok()?,
        }
    }
    String::from_utf8(writer.into_inner()).ok()
}

fn map_start(e: &BytesStart<'_>, scope: &NamespaceResolver, map: &mut dyn FnMut(&str) -> Option<String>) -> Option<BytesStart<'static>> {
    let mut out = BytesStart::new(e.name().as_ref().to_string());
    for a in e.attributes().with_checks(false) {
        let a = a.ok()?;
        let key = a.key.as_ref();
        let is_rel = matches!(scope.resolve_attribute(a.key).0, ResolveResult::Bound(Namespace(ns)) if ns == NS_REL || ns == NS_REL_STRICT);
        if is_rel {
            let new = map(&a.normalized_value(XmlVersion::Explicit1_0).ok()?)?;
            out.push_attribute(Attribute { key: QName(key), value: Cow::Owned(esc_attr(&new)) });
        } else {
            // A value that was quoted with `'` can hold a `"`.
            let value = if a.value.contains('"') { Cow::Owned(a.value.replace('"', "&quot;")) } else { a.value.clone() };
            out.push_attribute(Attribute { key: QName(key), value });
        }
    }
    Some(out)
}
