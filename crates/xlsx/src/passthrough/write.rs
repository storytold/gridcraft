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

impl KeptOut {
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
        let lower = original.to_ascii_lowercase();
        let own = OWN_DIRS.iter().any(|d| lower.starts_with(d));
        if own && self.used.insert(lower) {
            return original.to_string();
        }
        let (dir, file) = package::split_dir(original);
        let (stem, ext) = match file.rsplit_once('.') {
            Some((s, e)) => (s, format!(".{e}")),
            None => (file, String::new()),
        };
        let stem = if own { format!("{stem}_") } else { "kept".to_string() };
        loop {
            self.n = self.n.saturating_add(1);
            let file = format!("{stem}{}{ext}", self.n);
            let cand = if dir.is_empty() { file } else { format!("{dir}/{file}") };
            if self.used.insert(cand.to_ascii_lowercase()) || self.n == u32::MAX {
                return cand;
            }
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
                None => out.push_attribute(Attribute { key: a.key, value: Cow::Owned(a.value.to_string()) }),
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
fn write_parts_named(out: &mut Out, parts: &[PreservedPart], mut names: NameMap) -> NameMap {
    for p in parts {
        names.entry(normalize(&p.name)).or_insert_with(|| out.kept.claim(&p.name));
    }
    let own: HashSet<String> = names.values().cloned().collect();
    for (k, v) in &out.kept.wb_names {
        names.entry(k.clone()).or_insert_with(|| v.clone());
    }
    let mut written = HashSet::new();
    for p in parts {
        let Some(new) = names.get(&normalize(&p.name)).cloned() else { continue };
        if !own.contains(&new) || !written.insert(new.clone()) {
            continue;
        }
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
            out.part(&rels_part_name(&new), None, part_rels_xml(&p.rels, &names).into_bytes());
        }
    }
    names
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

/// The part names reachable from `roots` through kept parts' relationships (normalized).
fn reachable<'a>(p: &Preserved, roots: impl IntoIterator<Item = &'a PreservedRel>) -> HashSet<String> {
    let by_name: HashMap<String, &PreservedPart> = p.parts.iter().map(|q| (normalize(&q.name), q)).collect();
    let mut seen = HashSet::new();
    let mut queue: VecDeque<String> = roots.into_iter().map(|r| normalize(&r.target)).collect();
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
    qualifiers_in(formula).into_iter().map(|q| q.name).filter(|name| !name.starts_with('[')).collect()
}

/// Whether a formula refers into a linked workbook (`[1]Sheet!A1`, `[1]!Name`); `[0]` is the
/// workbook itself.
fn names_linked_workbook(formula: &str) -> bool {
    qualifiers_in(formula).iter().any(|q| q.name.starts_with('[') && !q.name.starts_with("[0]"))
}

/// What stands before a `!` of a formula: its characters there, and the name without its quotes.
struct Qualifier {
    at: std::ops::Range<usize>,
    name: String,
}

fn qualifiers_in(formula: &str) -> Vec<Qualifier> {
    let mut names = vec![];
    let chars: Vec<char> = formula.chars().collect();
    let at = |i: usize| chars.get(i).copied();
    let mut i = 0;
    while let Some(c) = at(i) {
        let mut name = String::new();
        let start = i;
        if c == '"' {
            // Text holds no references. A doubled quote in it ends one text and starts the next.
            i += 1;
            while at(i).is_some_and(|c| c != '"') {
                i += 1;
            }
            i += 1;
            continue;
        }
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
            while let Some(c) = at(i).filter(|c| !matches!(c, '!' | ',' | '(' | ')' | '\'' | '"' | ' ')) {
                name.push(c);
                i += 1;
            }
            if name == "#REF" {
                // The error `#REF!`: a sheet called `#REF` is quoted. No sheet's name has a `:`.
                name.push(':');
            }
        }
        if at(i) == Some('!') {
            if !name.is_empty() {
                names.push(Qualifier { at: start..i, name });
            }
            i += 1;
            // In `Data!$A$1:Data!$A$3` the second name starts after the `:`, not at the cell.
            let cell = chars.iter().skip(i).take_while(|c| !matches!(c, ':' | '!' | ',' | '(' | ')' | '\'' | '"' | ' ')).count();
            if at(i + cell) == Some(':') {
                i += cell + 1;
            }
        } else if i == start {
            i += 1;
        }
    }
    names
}

/// `formula` with its references to the sheet `old` on `new`, which is written as it is given;
/// `None` when it has none.
fn rename_in_formula(formula: &str, old: &str, new: &str) -> Option<String> {
    let chars: Vec<char> = formula.chars().collect();
    let (mut out, mut last) = (String::new(), 0);
    for q in qualifiers_in(formula).into_iter().filter(|q| same_sheet(&q.name, old)) {
        out.extend(chars.get(last..q.at.start)?);
        out.push_str(new);
        last = q.at.end;
    }
    if last == 0 {
        return None;
    }
    out.extend(chars.get(last..)?);
    Some(out)
}

/// A chart part with its references to the sheet `old` on `new`. Only the text of an element with
/// such a reference is written again; every other byte is as it was. `None` when there is none, or
/// the XML is damaged or not UTF-8. References are in formulas (`c:f`, `c15:f`, `cx:f`), in the
/// `c15:sqref` of filtered series and categories, and in the `cx:nf` that names a dimension.
fn rename_in_chart(data: &[u8], old: &str, new: &str) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(data).ok()?;
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = Reader::from_str(body);
    let mut out = text.get(..text.len() - body.len())?.to_string();
    let mut last = 0;
    loop {
        match reader.read_event().ok()? {
            Event::Eof => break,
            Event::Start(e) if matches!(e.local_name().as_ref(), "f" | "nf" | "sqref") => {
                let start = usize::try_from(reader.buffer_position()).ok()?;
                let span = reader.read_to_end(e.name()).ok()?;
                let end = usize::try_from(span.end).ok()?;
                // Parsed, so CDATA and a comment in it read as in `chart_formulas`.
                let element = xml::parse(format!("<f>{}</f>", body.get(start..end)?).as_bytes()).ok()?;
                if element.children.is_empty()
                    && let Some(formula) = rename_in_formula(&element.text, old, new)
                {
                    out.push_str(body.get(last..start)?);
                    out.push_str(&xml::esc(&formula));
                    last = end;
                }
            }
            _ => {}
        }
    }
    if last == 0 {
        return None;
    }
    out.push_str(body.get(last..)?);
    Some(out.into_bytes())
}

/// Moves what the kept chart sheets plot on the sheet `old` to `new`, the name it was just given,
/// so that a save still writes them back (see [`chart_sheet_usable`]). `None` is for a deleted
/// sheet: its references become `#REF!`, so they don't follow another sheet that takes its name.
pub fn rename_in_chart_sheets(wb: &mut Workbook, old: &str, new: Option<&str>) {
    let Some(p) = wb.preserved.as_deref().filter(|p| !p.sheets.is_empty()) else { return };
    let new = new.map_or_else(|| "#REF".to_string(), gridcraft_core::addr::quote_sheet);
    let roots: HashSet<&str> = p.sheets.iter().map(|s| s.rel_id.as_str()).collect();
    let plotted = reachable(p, p.rels.iter().filter(|r| roots.contains(r.id.as_str())));
    let is_chart = |q: &PreservedPart| q.content_type.contains("chart") && plotted.contains(&normalize(&q.name));
    let renamed: HashMap<usize, Vec<u8>> =
        p.parts.iter().enumerate().filter(|(_, q)| is_chart(q)).filter_map(|(i, q)| Some((i, rename_in_chart(&q.data, old, &new)?))).collect();
    if let Some(kept) = wb.preserved.as_mut().filter(|_| !renamed.is_empty()) {
        let parts = &mut Arc::make_mut(kept).parts;
        for (i, data) in renamed {
            if let Some(part) = parts.get_mut(i) {
                part.data = data.into();
            }
        }
    }
}

/// Whether a kept chart sheet can be written back: its chart's series must still refer to sheets
/// that exist (the chart is kept as it was, so a series on a deleted sheet would be left pointing
/// at nothing), and no worksheet may have taken its name.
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
    *usable
        .entry(normalize(&root.target))
        .or_insert_with(|| chart_sheet_formulas(p, root).iter().flat_map(|f| sheet_names_in(f)).all(|n| wb.sheets.iter().any(|w| same(&w.name, &n))))
}

/// The formulas of the chart parts a chart sheet's relationship reaches.
fn chart_sheet_formulas(p: &Preserved, root: &PreservedRel) -> Vec<String> {
    let parts = reachable(p, [root]);
    let mut formulas = vec![];
    for q in p.parts.iter().filter(|q| parts.contains(&normalize(&q.name)) && q.content_type.contains("chart")) {
        if let Ok(x) = xml::parse(&q.data) {
            chart_formulas(&x, &mut formulas);
        }
    }
    formulas
}

/// Whether a chart of the chart sheet plots a linked workbook. `linked` caches the verdict by the
/// normalized target of the chart sheet's relationship, as in [`chart_sheet_usable`].
fn chart_sheet_linked(p: &Preserved, s: &PreservedSheet, linked: &mut HashMap<String, bool>) -> bool {
    let Some(root) = p.rels.iter().find(|r| r.id == s.rel_id) else { return false };
    *linked.entry(normalize(&root.target)).or_insert_with(|| chart_sheet_formulas(p, root).iter().any(|f| names_linked_workbook(f)))
}

/// The chart sheets no save of `wb` can write back (see [`chart_sheet_usable`]).
pub fn unusable_chart_sheets(wb: &Workbook) -> Vec<&PreservedSheet> {
    let Some(p) = wb.preserved.as_deref() else { return vec![] };
    let mut usable = HashMap::new();
    p.sheets.iter().filter(|s| !chart_sheet_usable(wb, p, s, &mut usable)).collect()
}

/// The chart sheets an XLSX save of `wb` keeps and a native JSON save can't: their charts plot a
/// linked workbook, and the native format doesn't keep the links their `[n]` references go through.
pub fn native_chart_sheet_omissions(wb: &Workbook) -> Vec<&PreservedSheet> {
    let Some(p) = wb.preserved.as_deref() else { return vec![] };
    let (mut usable, mut linked) = (HashMap::new(), HashMap::new());
    p.sheets.iter().filter(|s| chart_sheet_usable(wb, p, s, &mut usable) && chart_sheet_linked(p, s, &mut linked)).collect()
}

/// `wb` as a native JSON save writes it: without the chart sheets an XLSX save drops (see
/// [`chart_sheet_usable`]) and without those in [`native_chart_sheet_omissions`]. `None` when it
/// keeps them all.
pub fn native_workbook(wb: &Workbook) -> Option<Workbook> {
    let p = wb.preserved.as_deref()?;
    let (mut usable, mut linked) = (HashMap::new(), HashMap::new());
    let sheets: Vec<PreservedSheet> =
        p.sheets.iter().filter(|s| chart_sheet_usable(wb, p, s, &mut usable) && !chart_sheet_linked(p, s, &mut linked)).cloned().collect();
    if sheets.len() == p.sheets.len() {
        return None;
    }
    let mut out = wb.clone();
    out.preserved = Some(Arc::new(Preserved { sheets, ..p.clone() }));
    Some(out)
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
    write_parts_named(out, &k.parts, NameMap::from([(normalize(&k.part), name.to_string())]));
    drawing_rels.add("chart", &format!("/{name}"))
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
    // Pivot caches no kept PivotTable uses any more (their sheets were deleted). A kept PivotTable
    // is normally the sheet's, but the data-model writer keeps its definition at the workbook
    // level with a sheet relationship, so both owners count — and a workbook-level definition
    // only counts while a surviving sheet still relates to it.
    let sheet_owned = |name: &str| {
        let wanted = normalize(name);
        wb.sheets.iter().any(|sheet| {
            sheet
                .preserved
                .as_deref()
                .is_some_and(|q| q.rels.iter().any(|rel| !rel.external && rel.rel_type.ends_with("/pivotTable") && normalize(&rel.target) == wanted))
        })
    };
    let kept_parts = || {
        p.parts
            .iter()
            .filter(|part| part.content_type != CT_PIVOT_TABLE || sheet_owned(&part.name))
            .chain(wb.sheets.iter().filter_map(|s| s.preserved.as_deref()).flat_map(|q| q.parts.iter()))
    };
    let mut used_caches: HashSet<String> = kept_parts()
        .flat_map(|part| part.rels.iter())
        .filter(|r| !r.external && is_kind(r, &["pivotCacheDefinition"]))
        .map(|r| normalize(&r.target))
        .collect();
    // A PivotTable can name its cache only by the workbook's `cacheId`.
    let cache_of_id: HashMap<u32, String> = p
        .elements
        .iter()
        .filter(|e| e.slot == "pivotCache")
        .filter_map(|e| {
            let x = xml::parse(e.xml.as_bytes()).ok()?;
            let rel = p.rels.iter().find(|r| Some(r.id.as_str()) == x.attr("id"))?;
            Some((x.attr_u32("cacheId")?, normalize(&rel.target)))
        })
        .collect();
    used_caches.extend(
        kept_parts()
            .filter(|part| part.content_type == CT_PIVOT_TABLE)
            .filter_map(|part| xml::parse(&part.data).ok()?.attr_u32("cacheId"))
            .filter_map(|id| cache_of_id.get(&id).cloned()),
    );
    let unused_caches: Vec<&PreservedRel> =
        p.rels.iter().filter(|r| !r.external && is_kind(r, &["pivotCacheDefinition"]) && !used_caches.contains(&normalize(&r.target))).collect();
    let mut dropped_ids: HashSet<&str> = dropped.iter().map(|s| s.rel_id.as_str()).collect();
    dropped_ids.extend(unused_caches.iter().map(|r| r.id.as_str()));
    // Parts reached only by dropped chart sheets and pivot caches go with them.
    let mut gone = reachable(p, dropped.iter().filter_map(|s| root_of(s)).chain(unused_caches.iter().copied()));
    // A workbook-level PivotTable definition whose sheet was deleted is an orphan: it stays out
    // of the cache scans above and its parts go with it.
    for part in p.parts.iter().filter(|part| part.content_type == CT_PIVOT_TABLE && !sheet_owned(&part.name)) {
        let root = PreservedRel { id: String::new(), rel_type: String::new(), target: part.name.clone(), external: false };
        gone.extend(reachable(p, [&root]));
    }
    if !gone.is_empty() {
        for n in reachable(p, p.rels.iter().filter(|r| !dropped_ids.contains(r.id.as_str()))) {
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
    let pivot_caches: Vec<(u32, String)> = p
        .elements
        .iter()
        .filter(|e| e.slot == "pivotCache")
        .filter_map(|e| {
            let x = xml::parse(e.xml.as_bytes()).ok()?;
            Some((x.attr_u32("cacheId")?, ids.get(x.attr("id")?)?.clone()))
        })
        .collect();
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
pub fn write_package_rels(wb: &Workbook, root: &mut Rels, out: &mut Out) {
    crate::document_properties::write(wb, root, out);
    for (ty, target, external) in std::mem::take(&mut out.kept.root) {
        root.add_raw(&ty, &target, external);
    }
}
