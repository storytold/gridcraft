use super::read::{map_rel_ids, vml_block_max};
use super::*;

// ---------------------------------------------------------------- writing

/// Names given to kept parts while a package is written.
#[derive(Default)]
pub struct KeptOut {
    used: HashSet<String>,
    n: u32,
    /// The highest VML shape block a kept header and footer drawing uses: notes go after it.
    vml_blocks: u32,
    /// Package-root relationships (type, target, external), added when `_rels/.rels` is written.
    root: Vec<(String, String, bool)>,
    /// Written name of every kept part claimed so far, package-wide: a part's relationships may
    /// point at a part another owner holds (a sheet's PivotTable points at the workbook's cache).
    names: NameMap,
    /// Every emitted copy for each normalized source path when several distinct parts share one
    /// source name.
    copies: HashMap<String, Vec<String>>,
    /// Written names already emitted, package-wide, with what was emitted under them: a shared part
    /// can be kept by several sheets and must appear once, while two *different* parts can share a
    /// source name (sheets combined from two workbooks) and each needs its own ZIP entry.
    written: HashMap<String, WrittenPart>,
    /// Names of the workbook's kept parts, which sheets' kept parts can refer to (the cache of a
    /// kept PivotTable).
    pub(super) wb_names: NameMap,
    /// The `cacheId`s of the workbook's kept pivot caches: a kept PivotTable that names its cache
    /// only by id is written only when its cache is among them.
    pub(super) cache_ids: HashSet<u32>,
    patches: StylePatches,
    /// One point budget for rechecking kept PivotChart caches throughout this save.
    chart_cache_budget: Option<crate::chart::ChartReadBudget>,
}

/// What a kept part emitted under a written name carried, so a later part with the same source
/// name can be told from the same part kept twice.
struct WrittenPart {
    content_type: String,
    data: Arc<[u8]>,
    /// The relationships XML emitted with the part, targets already resolved to written names. Two
    /// parts can share a source name and their bytes and still point at different output parts;
    /// writing them under one name skipped the second rels part and left its owner pointing at the
    /// first part's targets.
    rels_xml: String,
    /// The style references the part was written with; a part with different style mappings is
    /// not the same output part even when its bytes match.
    dxfs: Vec<(u32, gridcraft_model::Style)>,
    num_fmts: Vec<(u32, String)>,
}

impl KeptOut {
    /// Whether the part emitted as `name` is this part: the same source part can be kept by several
    /// owners, while two different parts can reuse a source name when sheets come from different
    /// workbooks. The comparison covers what would be written, including relationships resolved
    /// through `resolved` to their actual output names.
    fn same_part(&self, name: &str, part: &PreservedPart, resolved: &NameMap) -> bool {
        self.written.get(name).is_some_and(|written| {
            written.content_type.eq_ignore_ascii_case(&part.content_type)
                && (Arc::ptr_eq(&written.data, &part.data) || written.data == part.data)
                && written.dxfs == part.dxfs
                && written.num_fmts == part.num_fmts
                && written.rels_xml == part_rels_xml(&part.rels, resolved)
        })
    }

    /// Records `part` as emitted under `name`; false when that name already holds an equal part.
    fn write_once(&mut self, name: &str, part: &PreservedPart, resolved: &NameMap) -> bool {
        if self.written.contains_key(name) {
            return false;
        }
        self.written.insert(
            name.to_string(),
            WrittenPart {
                content_type: part.content_type.clone(),
                data: part.data.clone(),
                rels_xml: part_rels_xml(&part.rels, resolved),
                dxfs: part.dxfs.clone(),
                num_fmts: part.num_fmts.clone(),
            },
        );
        true
    }

    /// Reserves a part name GridCraft writes itself, so kept parts don't take it. False when it is
    /// taken.
    pub fn reserve(&mut self, name: &str) -> bool {
        self.used.insert(name.to_ascii_lowercase())
    }

    /// Reserves the VML shape blocks the kept header and footer drawings of `wb` use, so that the
    /// notes drawings GridCraft writes don't reuse their shape ids.
    pub fn reserve_vml_blocks(&mut self, wb: &Workbook) {
        let vmls =
            wb.sheets.iter().filter_map(|s| s.preserved.as_deref()).flat_map(|p| &p.parts).filter(|q| q.content_type.eq_ignore_ascii_case(CT_VML));
        let max = vmls.map(|q| vml_block_max(&String::from_utf8_lossy(&q.data))).max().unwrap_or(0);
        self.vml_blocks = u32::try_from(max).unwrap_or(u32::MAX);
    }

    /// The shape block of the `n`th notes drawing.
    pub fn notes_block(&self, n: u32) -> u32 {
        n.saturating_add(self.vml_blocks)
    }

    /// A part name for a kept part: its original name when that can't collide with anything
    /// written, otherwise a fresh one in the same folder.
    pub(crate) fn claim(&mut self, original: &str) -> String {
        claim_name(&mut self.used, &mut self.n, original)
    }

    /// Records the written name of a kept part that bypasses [`write_parts_named`] (a kept VML).
    pub(crate) fn record_name(&mut self, original: &str, written: &str) {
        let key = normalize(original);
        self.names.entry(key.clone()).or_insert_with(|| written.to_string());
        self.record_copy(&key, written);
    }

    pub(crate) fn record_copy(&mut self, source: &str, written: &str) {
        let copies = self.copies.entry(source.to_string()).or_default();
        if !copies.iter().any(|existing| existing.eq_ignore_ascii_case(written)) {
            copies.push(written.to_string());
        }
    }

    /// Source part name (normalized) → every written copy emitted for it.
    pub(crate) fn copies(&self) -> &KeptCopies {
        &self.copies
    }
}

/// [`KeptOut::claim`] over the naming state, so names can be settled before they are committed.
fn claim_name(used: &mut HashSet<String>, n: &mut u32, original: &str) -> String {
    let lower = original.to_ascii_lowercase();
    let own = OWN_DIRS.iter().any(|d| lower.starts_with(d));
    if own && used.insert(lower) {
        return original.to_string();
    }
    let (dir, file) = package::split_dir(original);
    let (stem, ext) = match file.rsplit_once('.') {
        Some((s, e)) => (s, format!(".{e}")),
        None => (file, String::new()),
    };
    let stem = if own { format!("{stem}_") } else { "kept".to_string() };
    loop {
        *n = n.saturating_add(1);
        let file = format!("{stem}{}{ext}", n);
        let cand = if dir.is_empty() { file } else { format!("{dir}/{file}") };
        if used.insert(cand.to_ascii_lowercase()) || *n == u32::MAX {
            return cand;
        }
    }
}

/// Rewrites the values of `dxfId` and `numFmtId` attributes through the maps (ids not in a map
/// are kept). `None` when the XML is damaged.
fn map_style_ids(data: &[u8], dxfs: &HashMap<u32, u32>, fmts: &HashMap<u32, u32>) -> Option<Vec<u8>> {
    let text = xml::to_utf8(data);
    let mut reader = Reader::from_reader(text.as_ref());
    let mut writer = Writer::new(Vec::with_capacity(data.len()));
    let mut buf = vec![];
    let map = |e: &BytesStart<'_>| -> Option<BytesStart<'static>> {
        let name = e.name().as_ref().to_owned();
        let mut out = BytesStart::new(name);
        for a in e.attributes().with_checks(false) {
            let a = a.ok()?;
            let k = a.key.local_name();
            let table = match k.as_ref() {
                "dxfId" => Some(dxfs),
                "numFmtId" => Some(fmts),
                _ => None,
            };
            let new = table.and_then(|t| a.value.trim().parse::<u32>().ok().and_then(|id| t.get(&id)));
            match new {
                Some(n) => out.push_attribute(Attribute { key: a.key, value: Cow::Owned(n.to_string()) }),
                None => out.push_attribute(Attribute { key: a.key, value: a.value.clone() }),
            }
        }
        Some(out)
    };
    loop {
        match reader.read_event_into(&mut buf).ok()? {
            Event::Eof => break,
            Event::Start(e) => writer.write_event(Event::Start(map(&e)?)).ok()?,
            Event::Empty(e) => writer.write_event(Event::Empty(map(&e)?)).ok()?,
            ev => writer.write_event(ev).ok()?,
        }
        buf.clear();
    }
    Some(writer.into_inner())
}

/// Kept parts whose style ids are renumbered once the styles part is written.
#[derive(Default)]
pub struct StylePatches {
    /// (written part name, source bytes, dxf id map, source number format id → code).
    pub(super) list: Vec<StylePatch>,
}

pub(super) type StylePatch = (String, Arc<[u8]>, HashMap<u32, u32>, Vec<(u32, String)>);

impl KeptOut {
    /// Number format codes kept parts refer to (to be registered in the styles part).
    pub fn num_fmt_codes(&self) -> Vec<String> {
        let mut v: Vec<String> = vec![];
        for (_, _, _, fmts) in &self.patches.list {
            for (_, code) in fmts {
                if !v.contains(code) {
                    v.push(code.clone());
                }
            }
        }
        v
    }
}

/// Renumbers the `dxfId` and `numFmtId` attributes of kept PivotTables and pivot caches to the
/// written styles part. `fmt_id` maps a number format code to its id there.
pub fn finish_style_ids(out: &mut Out, fmt_id: &dyn Fn(&str) -> Option<u32>) {
    for (name, data, dxfs, fmts) in std::mem::take(&mut out.kept.patches.list) {
        let fmts: HashMap<u32, u32> = fmts.iter().filter_map(|(old, code)| Some((*old, fmt_id(code)?))).collect();
        if let Some(x) = map_style_ids(&data, &dxfs, &fmts) {
            out.replace(&name, x);
        }
    }
}

/// Original part name (normalized) → written part name.
pub(super) type NameMap = HashMap<String, String>;
pub(crate) type KeptCopies = HashMap<String, Vec<String>>;

fn rel_target(r: &PreservedRel, names: &NameMap) -> Option<String> {
    if r.external { Some(r.target.clone()) } else { names.get(&normalize(&r.target)).map(|n| format!("/{n}")) }
}

/// A kept part's relationships, ids unchanged, targets renamed.
pub(super) fn part_rels_xml(rels: &[PreservedRel], names: &NameMap) -> String {
    let mut s = format!("{XML_DECL}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
    for r in rels {
        let Some(target) = rel_target(r, names) else { continue };
        let _ = write!(
            s,
            "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\"{}/>",
            esc_attr(&r.id),
            esc_attr(&r.rel_type),
            esc_attr(&target),
            if r.external { " TargetMode=\"External\"" } else { "" }
        );
    }
    s.push_str("</Relationships>");
    s
}

pub(super) fn write_parts(out: &mut Out, parts: &[PreservedPart]) -> NameMap {
    write_parts_named(out, parts, NameMap::new())
}

/// [`write_parts`] with some parts' new names already chosen in `names`.
fn write_parts_named(out: &mut Out, parts: &[PreservedPart], names: NameMap) -> NameMap {
    // The caller's choices win; every other source name resolves to the part already emitted under
    // it when the emitted output (bytes, styles and resolved relationships) matches, and to a fresh
    // name when a different part reuses the name.
    let caller_keys: HashSet<String> = names.keys().cloned().collect();
    let mut names = names;
    // A fresh target name changes what its owners' relationships resolve to, so settle the names to
    // a fixed point before writing anything: a part that looked shareable can need its own name
    // once the part it points at gets one.
    let mut used = out.kept.used.clone();
    let mut n = out.kept.n;
    let mut fresh: HashMap<String, String> = HashMap::new();
    loop {
        let mut resolved = out.kept.names.clone();
        resolved.extend(names.iter().map(|(k, v)| (k.clone(), v.clone())));
        resolved.extend(fresh.iter().map(|(k, v)| (k.clone(), v.clone())));
        let mut changed = false;
        for p in parts {
            let key = normalize(&p.name);
            if caller_keys.contains(&key) || fresh.contains_key(&key) {
                continue;
            }
            let reusable = out.kept.names.get(&key).is_some_and(|existing| out.kept.same_part(existing, p, &resolved));
            if !reusable {
                let claimed = claim_name(&mut used, &mut n, &p.name);
                fresh.insert(key, claimed);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    out.kept.used = used;
    out.kept.n = n;
    for p in parts {
        let key = normalize(&p.name);
        if names.contains_key(&key) {
            continue;
        }
        if let Some(claimed) = fresh.get(&key) {
            names.insert(key, claimed.clone());
        } else if let Some(existing) = out.kept.names.get(&key) {
            names.insert(key, existing.clone());
        }
    }
    for (k, v) in &names {
        out.kept.names.entry(k.clone()).or_insert_with(|| v.clone());
    }
    // The owner's relationships may point at a part another owner holds (a sheet's PivotTable at the
    // workbook's cache), so resolve them through the package-wide map with this call's decisions on
    // top.
    let mut resolved = out.kept.names.clone();
    resolved.extend(names.iter().map(|(k, v)| (k.clone(), v.clone())));
    for p in parts {
        let key = normalize(&p.name);
        let Some(new) = resolved.get(&key).cloned() else { continue };
        if !out.kept.write_once(&new, p, &resolved) {
            continue;
        }
        out.kept.record_copy(&key, &new);
        // The model database is found by extension, as Excel writes it (`Default
        // Extension="data"`). Another `.data` part with a different content type keeps its own
        // `Override`, because only one default per extension exists.
        if p.content_type.eq_ignore_ascii_case(crate::pivot_model::CT_MODEL_DATA)
            && new.to_ascii_lowercase().ends_with(".data")
            && out.default_type("data", &p.content_type)
        {
            out.part(&new, None, p.data.to_vec());
        } else {
            out.part(&new, Some(&p.content_type), p.data.to_vec());
        }
        if !p.dxfs.is_empty() || !p.num_fmts.is_empty() {
            let dxfs = p.dxfs.iter().map(|(old, s)| (*old, crate::styles::dxf_id(&mut out.dxfs, s))).collect();
            out.kept.patches.list.push((new.clone(), p.data.clone(), dxfs, p.num_fmts.clone()));
        }
        if !p.rels.is_empty() {
            out.part(&rels_part_name(&new), None, part_rels_xml(&p.rels, &resolved).into_bytes());
        }
    }
    resolved
}

/// Adds the owner's relationships; returns old id → new id.
pub(super) fn attach(rels: &mut Rels, list: &[PreservedRel], names: &NameMap) -> HashMap<String, String> {
    let mut ids = HashMap::new();
    for r in list {
        if let Some(target) = rel_target(r, names) {
            let id = rels.add_raw(&r.rel_type, &target, r.external);
            ids.insert(r.id.clone(), id);
        }
    }
    ids
}

pub(super) fn remap(x: &str, ids: &HashMap<String, String>) -> Option<String> {
    map_rel_ids(x, &mut |id| ids.get(id).cloned())
}

/// A kept chart sheet being written: its `<sheet>` entry's fields and its new relationship id.
pub struct KeptSheet {
    before: usize,
    name: String,
    visibility: Visibility,
    rid: String,
    sheet_id: u32,
}

/// The `sheetId`s of the written sheets: each keeps the one the file gave it, unless another
/// sheet took it first (a copied sheet) or it has none (a new sheet), and those get the next id
/// that no sheet asks for.
pub struct SheetIds {
    wanted: HashSet<u32>,
    given: HashSet<u32>,
    next: u32,
}

impl SheetIds {
    pub fn new(wb: &Workbook, kept: &WorkbookKept) -> SheetIds {
        let wanted: HashSet<u32> = wb.sheets.iter().map(|s| s.file_id).chain(kept.sheets.iter().map(|s| s.sheet_id)).filter(|&id| id != 0).collect();
        SheetIds { wanted, given: HashSet::new(), next: 1 }
    }

    pub fn take(&mut self, wanted: u32) -> u32 {
        if wanted != 0 && self.given.insert(wanted) {
            return wanted;
        }
        while self.wanted.contains(&self.next) || self.given.contains(&self.next) {
            self.next += 1;
        }
        self.given.insert(self.next);
        self.next
    }
}

/// The workbook's kept content as written.
#[derive(Default)]
pub struct WorkbookKept {
    /// Workbook XML elements that go right after `<sheets>` (`<externalReferences>`).
    pub elements: String,
    sheets: Vec<KeptSheet>,
    /// The imported active chart's final file index if it has survived filtering.
    pub active_chart_tab: Option<usize>,
    /// Kept pivot caches: (`cacheId`, new relationship id).
    pivot_caches: Vec<(u32, String)>,
}

impl WorkbookKept {
    /// The `cacheId`s of the kept pivot caches (written PivotTables must not reuse them).
    pub fn pivot_cache_ids(&self) -> Vec<u32> {
        self.pivot_caches.iter().map(|(id, _)| *id).collect()
    }

    /// The `<pivotCache>` entries of the kept pivot caches.
    pub fn pivot_cache_entries(&self) -> String {
        let mut x = String::new();
        for (id, rid) in &self.pivot_caches {
            let _ = write!(x, "<pivotCache cacheId=\"{id}\" r:id=\"{}\"/>", esc_attr(rid));
        }
        x
    }

    /// Where the model's sheet `i` is in the file's sheet list: chart sheets come between worksheets.
    pub fn file_index(&self, i: usize) -> usize {
        i + self.sheets.iter().filter(|s| s.before <= i).count()
    }

    /// The `<sheet>` entries of the chart sheets that go right before the model's sheet `i`
    /// (`i` = the number of sheets for those that come last), with their ids from `ids`.
    pub fn sheet_entries(&self, i: usize, last: bool, ids: &mut SheetIds) -> String {
        let mut x = String::new();
        for s in self.sheets.iter().filter(|s| if last { s.before >= i } else { s.before == i }) {
            let state = match s.visibility {
                Visibility::Visible => "",
                Visibility::Hidden => " state=\"hidden\"",
                Visibility::VeryHidden => " state=\"veryHidden\"",
            };
            let name: String = s.name.chars().take(31).collect();
            let id = ids.take(s.sheet_id);
            let _ = write!(x, "<sheet name=\"{}\" sheetId=\"{id}\"{state} r:id=\"{}\"/>", esc_attr(&name), esc_attr(&s.rid));
        }
        x
    }
}

/// The part names reachable from `root` through kept parts' relationships (normalized).
fn reachable(p: &Preserved, root: &PreservedRel) -> HashSet<String> {
    let by_name: HashMap<String, &PreservedPart> = p.parts.iter().map(|q| (normalize(&q.name), q)).collect();
    let mut seen = HashSet::new();
    let mut queue = VecDeque::from([normalize(&root.target)]);
    while let Some(n) = queue.pop_front() {
        if !seen.insert(n.clone()) {
            continue;
        }
        if let Some(q) = by_name.get(&n) {
            queue.extend(q.rels.iter().filter(|r| !r.external).map(|r| normalize(&r.target)));
        }
    }
    seen
}

/// The sheet names the formulas of a kept chart-kind part refer to; `None` when its XML doesn't
/// parse. Parts without formulas (styles, colours) give none.
fn plotted_sheets(q: &PreservedPart) -> Option<Vec<String>> {
    if !q.content_type.contains("chart") {
        return Some(vec![]);
    }
    let x = xml::parse(&q.data).ok()?;
    let mut formulas = vec![];
    chart_formulas(&x, &mut formulas);
    Some(formulas.iter().flat_map(|f| sheet_names_in(f)).collect())
}

/// Sheet names as Excel compares them: the first 31 characters, ignoring ASCII case.
fn same_sheet(a: &str, b: &str) -> bool {
    a.chars().take(31).collect::<String>().eq_ignore_ascii_case(&b.chars().take(31).collect::<String>())
}

/// Every formula (`<c:f>`) of a chart part, depth first.
fn chart_formulas(el: &xml::El, out: &mut Vec<String>) {
    if el.name == "f" && !el.text.trim().is_empty() {
        out.push(el.text.trim().to_string());
    }
    for c in &el.children {
        chart_formulas(c, out);
    }
}

/// The sheet names a formula such as `'My Sheet'!$A$1:$A$9,Data!$B$1` refers to. References to
/// other workbooks (`[1]Sheet!A1`) are not sheets of this one and are left out.
pub(crate) fn sheet_names_in(formula: &str) -> Vec<String> {
    let mut names = vec![];
    let chars: Vec<char> = formula.chars().collect();
    let at = |i: usize| chars.get(i).copied();
    let mut i = 0;
    while let Some(c) = at(i) {
        let mut name = String::new();
        let start = i;
        if c == '\'' {
            i += 1;
            while let Some(c) = at(i) {
                if c == '\'' {
                    if at(i + 1) == Some('\'') {
                        name.push('\'');
                        i += 2;
                        continue;
                    }
                    break;
                }
                name.push(c);
                i += 1;
            }
            i += 1;
        } else {
            while let Some(c) = at(i).filter(|c| !matches!(c, '!' | ',' | '(' | ')' | '\'' | ' ')) {
                name.push(c);
                i += 1;
            }
        }
        if at(i) == Some('!') {
            if !name.is_empty() && !name.starts_with('[') {
                names.push(name);
            }
            i += 1;
        } else if i == start {
            i += 1;
        }
    }
    names
}

/// Whether a kept chart sheet can be written back: its chart's series must still refer to sheets
/// that exist under the same names (the chart is kept as it was, so a series on a deleted or
/// renamed sheet would be left pointing at nothing), and no worksheet may have taken its name.
///
/// `usable` caches, by the normalized target of the chart sheet's relationship, whether its graph
/// refers only to sheets that exist (`false` when the relationship is missing): entries sharing one
/// graph, under the same or different relationship ids, are analysed once, and only the verdict is
/// kept, not the references it came from.
fn chart_sheet_usable(wb: &Workbook, p: &Preserved, s: &PreservedSheet, usable: &mut HashMap<String, bool>) -> bool {
    let same = |a: &str, b: &str| a.chars().take(31).collect::<String>().eq_ignore_ascii_case(&b.chars().take(31).collect::<String>());
    if wb.sheets.iter().any(|w| same(&w.name, &s.name)) {
        return false;
    }
    let Some(root) = p.rels.iter().find(|r| r.id == s.rel_id) else { return false };
    *usable.entry(normalize(&root.target)).or_insert_with(|| {
        let parts = reachable(p, root);
        let mut formulas = vec![];
        for q in p.parts.iter().filter(|q| parts.contains(&normalize(&q.name)) && q.content_type.contains("chart")) {
            if let Ok(x) = xml::parse(&q.data) {
                chart_formulas(&x, &mut formulas);
            }
        }
        formulas.iter().flat_map(|f| sheet_names_in(f)).all(|n| wb.sheets.iter().any(|w| same(&w.name, &n)))
    })
}

/// The kept original of the embedded chart `ch` of `sheet`, when it can be written in place of
/// GridCraft's chart part: the chart is unchanged since it was read (moving or resizing it only
/// changes the drawing, which GridCraft writes), every sheet the kept formulas name still exists
/// under the same name (a rename or delete would leave them pointing at nothing), and the kept
/// XML still parses. When its caches can be fully compared within the cache budget, a
/// PivotChart's caches must also still match its live source cells: reopening stale caches
/// would replace the edited data with literals. `None` means: write the chart from the model,
/// with fresh caches. An incomplete comparison keeps the original XML.
pub fn kept_chart<'a>(wb: &Workbook, si: usize, sheet: &'a Sheet, ch: &Chart, out: &mut KeptOut) -> Option<&'a PreservedChart> {
    let k = sheet.preserved.as_deref()?.charts.iter().find(|k| k.id == ch.id)?;
    if unplaced(ch) != k.chart || !k.parts.iter().any(|q| normalize(&q.name) == normalize(&k.part)) {
        return None;
    }
    let names: Vec<Vec<String>> = k.parts.iter().map(plotted_sheets).collect::<Option<_>>()?;
    if !names.iter().flatten().all(|n| wb.sheets.iter().any(|w| same_sheet(&w.name, n))) {
        return None;
    }
    if ch.pivot.is_some() {
        let budget = out.chart_cache_budget.get_or_insert_with(crate::chart::ChartReadBudget::new);
        if budget.exceeded {
            return Some(k);
        }
        let part = k.parts.iter().find(|q| normalize(&q.name) == normalize(&k.part))?;
        let root = xml::parse(&part.data).ok()?;
        let (_, caches) = crate::chart::read_chart_with_budget(&root, budget)?;
        // A shortened cache can appear stale only because it no longer covers its range.
        // Keep the original when the bounded comparison could not read every cached point.
        if budget.exceeded {
            return Some(k);
        }
        let mut plotted = ch.clone();
        crate::chart::plot_cached(wb, si, &mut plotted, &caches);
        if plotted != *ch {
            return None;
        }
    }
    Some(k)
}

/// Writes a kept chart (see [`kept_chart`]): the chart part as `name` (the name GridCraft's writer
/// gives that chart), the parts behind it under fresh names. Returns the id of the drawing's new
/// relationship to it.
pub fn write_kept_chart(k: &PreservedChart, name: &str, drawing_rels: &mut Rels, out: &mut Out) -> String {
    // The package-wide name map may already resolve the source chart part to a name an earlier
    // drawing claimed. Point the relationship at the part actually emitted, not the requested
    // name, or a second drawing would reference a part that was skipped.
    let names = write_parts_named(out, &k.parts, NameMap::from([(normalize(&k.part), name.to_string())]));
    let emitted = names.get(&normalize(&k.part)).map(String::as_str).unwrap_or(name);
    drawing_rels.add("chart", &format!("/{emitted}"))
}

/// Writes the workbook's kept parts and relationships. Chart sheets that can't be written back
/// (see [`chart_sheet_usable`]) are left out with the parts only they reach.
pub fn write_workbook(wb: &Workbook, wb_rels: &mut Rels, out: &mut Out) -> WorkbookKept {
    let Some(p) = wb.preserved.as_deref() else { return WorkbookKept::default() };
    let (live, dropped): (Vec<&PreservedSheet>, Vec<&PreservedSheet>) = {
        let mut refs = HashMap::new();
        p.sheets.iter().partition(|s| chart_sheet_usable(wb, p, s, &mut refs))
    };
    let root_of = |s: &PreservedSheet| p.rels.iter().find(|r| r.id == s.rel_id);
    // The model-file writer keeps one `<pivotCaches>` wrapper with `<pivotCache>` children;
    // upstream's reader keeps one element per cache. Read both shapes.
    let cache_specs: Vec<(u32, String)> = p
        .elements
        .iter()
        .filter(|e| e.slot == "pivotCache" || e.slot == "pivotCaches")
        .filter_map(|e| {
            let x = xml::parse(e.xml.as_bytes()).ok()?;
            let mut out = Vec::new();
            if x.name == "pivotCaches" {
                for c in x.kids("pivotCache") {
                    if let (Some(id), Some(rid)) = (c.attr_u32("cacheId"), c.attr("r:id").or_else(|| c.attr("id"))) {
                        out.push((id, rid.to_string()));
                    }
                }
            } else if let (Some(id), Some(rid)) = (x.attr_u32("cacheId"), x.attr("r:id").or_else(|| x.attr("id"))) {
                out.push((id, rid.to_string()));
            }
            Some(out)
        })
        .flatten()
        .collect();
    // Definitions a live sheet still relates to. The model-file writer keeps its PivotTable parts
    // on the workbook, not on the sheet whose relationship points at them, so a workbook-owned
    // definition counts while such a relationship exists — and stops counting once its sheet is
    // deleted, which is what prunes the definition and its cache below.
    let live_tables: HashSet<String> = wb
        .sheets
        .iter()
        .flat_map(|s| s.preserved.as_deref().map(|p| p.rels.as_slice()).unwrap_or_default())
        .filter(|r| !r.external && is_kind(r, &["pivotTable"]))
        .map(|r| normalize(&r.target))
        .collect();
    let pivot_definition = |q: &PreservedPart| {
        let lower = q.name.to_ascii_lowercase();
        q.content_type.eq_ignore_ascii_case(CT_PIVOT_TABLE) || (lower.starts_with("xl/pivottables/") && lower.ends_with(".xml"))
    };
    let workbook_parts = || p.parts.iter().filter(|q| !pivot_definition(q) || live_tables.contains(&normalize(&q.name)));
    let sheet_parts = || workbook_parts().chain(wb.sheets.iter().filter_map(|s| s.preserved.as_deref()).flat_map(|q| q.parts.iter()));
    let mut used_caches: HashSet<String> = sheet_parts()
        .flat_map(|part| part.rels.iter())
        .filter(|r| !r.external && is_kind(r, &["pivotCacheDefinition"]))
        .map(|r| normalize(&r.target))
        .collect();
    // A PivotTable can name its cache only by the workbook's `cacheId`.
    let cache_of_id: HashMap<u32, String> = cache_specs
        .iter()
        .filter_map(|(id, rid)| {
            let rel = p.rels.iter().find(|r| r.id == *rid)?;
            Some((*id, normalize(&rel.target)))
        })
        .collect();
    used_caches.extend(
        sheet_parts()
            .filter(|part| part.content_type == CT_PIVOT_TABLE)
            .filter_map(|part| xml::parse(&part.data).ok()?.attr_u32("cacheId"))
            .filter_map(|id| cache_of_id.get(&id).cloned()),
    );
    let unused_caches: Vec<&PreservedRel> =
        p.rels.iter().filter(|r| !r.external && is_kind(r, &["pivotCacheDefinition"]) && !used_caches.contains(&normalize(&r.target))).collect();
    // A workbook-owned definition no live sheet relates to any more is gone with that sheet: drop
    // it too, or the package would keep a PivotTable nothing displays.
    let orphan_tables: Vec<&PreservedPart> = p.parts.iter().filter(|q| pivot_definition(q) && !live_tables.contains(&normalize(&q.name))).collect();
    let mut dropped_ids: HashSet<&str> = dropped.iter().map(|s| s.rel_id.as_str()).collect();
    dropped_ids.extend(unused_caches.iter().map(|r| r.id.as_str()));
    dropped_ids.extend(
        p.rels
            .iter()
            .filter(|r| !r.external && is_kind(r, &["pivotTable"]) && orphan_tables.iter().any(|q| q.name.eq_ignore_ascii_case(&r.target)))
            .map(|r| r.id.as_str()),
    );
    // Parts reached only by dropped chart sheets, pivot caches and orphan definitions go with them.
    let mut gone: HashSet<String> =
        dropped.iter().filter_map(|s| root_of(s)).chain(unused_caches.iter().copied()).flat_map(|r| reachable(p, r)).collect();
    gone.extend(orphan_tables.iter().map(|q| normalize(&q.name)));
    if !gone.is_empty() {
        let others = p.rels.iter().filter(|r| !dropped_ids.contains(r.id.as_str())).flat_map(|r| reachable(p, r));
        for n in others {
            gone.remove(&n);
        }
    }
    let parts: Vec<PreservedPart> = p.parts.iter().filter(|q| !gone.contains(&normalize(&q.name))).cloned().collect();
    let rels: Vec<PreservedRel> = p.rels.iter().filter(|r| !dropped_ids.contains(r.id.as_str())).cloned().collect();
    let names = write_parts(out, &parts);
    let ids = attach(wb_rels, &rels, &names);
    for r in &p.package_rels {
        if let Some(target) = rel_target(r, &names) {
            out.kept.root.push((r.rel_type.clone(), target, r.external));
        }
    }
    let pivot_caches: Vec<(u32, String)> = cache_specs.iter().filter_map(|(id, rid)| Some((*id, ids.get(rid)?.clone()))).collect();
    out.kept.wb_names = names;
    out.kept.cache_ids = pivot_caches.iter().map(|(id, _)| *id).collect();
    let sheets: Vec<_> = live
        .iter()
        .filter_map(|s| {
            Some(KeptSheet {
                before: s.before,
                name: s.name.clone(),
                visibility: s.visibility,
                rid: ids.get(&s.rel_id)?.clone(),
                sheet_id: s.sheet_id,
            })
        })
        .collect();
    for sheet in &sheets {
        let token = format!("chartsheet:{}", sheet.name.to_ascii_lowercase());
        out.kept.record_name(&token, &token);
    }
    let imported_rid = wb.active_sheet.imported_chart().and_then(|i| p.sheets.get(i)).and_then(|s| ids.get(&s.rel_id));
    let active_chart_tab = imported_rid.and_then(|rid| {
        sheets
            .iter()
            .enumerate()
            .find(|(_, sheet)| &sheet.rid == rid && sheet.visibility == Visibility::Visible)
            .map(|(i, sheet)| sheet.before.min(wb.sheets.len()) + i)
    });
    WorkbookKept {
        pivot_caches,
        elements: p.elements.iter().filter(|e| e.slot == "externalReferences").filter_map(|e| remap(&e.xml, &ids)).collect(),
        sheets,
        active_chart_tab,
    }
}

/// The workbook's kept elements of `slot` that refer to no part (`fileVersion`, `ext`).
pub fn workbook_elements(wb: &Workbook, slot: &str) -> String {
    let Some(p) = wb.preserved.as_deref() else { return String::new() };
    p.elements.iter().filter(|e| e.slot == slot).map(|e| e.xml.as_str()).collect()
}

/// Adds the kept package-root relationships (custom properties…) to `_rels/.rels`.
pub fn write_package_rels(root: &mut Rels, out: &mut Out) {
    for (ty, target, external) in std::mem::take(&mut out.kept.root) {
        root.add_raw(&ty, &target, external);
    }
}
