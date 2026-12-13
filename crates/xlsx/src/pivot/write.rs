use super::*;
use crate::IoError;
use std::collections::HashSet;

#[derive(Default)]
struct Stats {
    blank: bool,
    text: bool,
    number: bool,
    non_int: bool,
    boolean: bool,
    error: bool,
    long: bool,
    min: f64,
    max: f64,
}

impl Stats {
    fn add(&mut self, v: &Value) {
        match v {
            Value::Empty => self.blank = true,
            Value::Number(n) => {
                if !self.number {
                    self.min = *n;
                    self.max = *n;
                }
                self.number = true;
                self.min = self.min.min(*n);
                self.max = self.max.max(*n);
                if n.fract() != 0.0 {
                    self.non_int = true;
                }
            }
            Value::Text(t) => {
                self.text = true;
                if t.chars().count() > 255 {
                    self.long = true;
                }
            }
            Value::Bool(_) => self.boolean = true,
            Value::Error(_) => self.error = true,
            Value::Array(_) => self.add(&v.scalar()),
        }
    }
    /// Excel counts booleans and errors as strings in the cache field flags.
    fn strings(&self) -> bool {
        self.text || self.boolean || self.error
    }
    /// Kinds for `containsMixedTypes`: strings (text, booleans, errors) and numbers.
    fn kinds(&self) -> usize {
        usize::from(self.strings()) + usize::from(self.number)
    }
}

/// Date grouping of a cache field.
struct Group {
    by: PivotDateGroup,
    /// The database field the grouping applies to.
    base: usize,
    /// The next (coarser) grouping field of the same base.
    par: Option<usize>,
    start: f64,
    end: f64,
    /// Group item captions, including the `<start` and `>end` items.
    items: Vec<String>,
}

struct CField {
    name: String,
    /// Column offset in the source (database fields only).
    col: Option<u32>,
    stats: Stats,
    /// Shared items (written when `itemized`).
    items: Vec<Value>,
    index: HashMap<Key, u32>,
    itemized: bool,
    group: Option<Group>,
    /// A calculated field's formula (without `=`); such fields aren't database fields.
    formula: Option<String>,
}

impl CField {
    /// Item captions the PivotTable's `<item x>` indices refer to.
    fn item_labels(&self) -> Vec<String> {
        match &self.group {
            Some(g) => g.items.clone(),
            None => self.items.iter().map(label).collect(),
        }
    }
}

/// A cache built from a PivotTable's source.
struct Cache {
    fields: Vec<CField>,
    /// Pivot field → cache field, by the pivot field's position in rows, then columns.
    axis_map: Vec<Option<usize>>,
    source_xml: String,
    records: Option<(u64, String)>,
}

/// PivotTables being written; the tables themselves are finished after the styles part (their
/// value number formats need style number-format ids).
#[derive(Default)]
pub struct PivotWriter {
    /// (cache id, workbook-relative part name).
    caches: Vec<(u32, String)>,
    pending: Vec<Pending>,
    tables: u32,
    /// Cache ids taken by kept pivot caches (PivotTables on another workbook).
    reserved: Vec<u32>,
    /// `<pivotCache>` entries of the kept caches.
    kept_entries: String,
    next_id: u32,
}

struct Pending {
    part: String,
    sheet: usize,
    idx: usize,
    cache_id: u32,
    cache: Cache,
}

impl PivotWriter {
    /// A writer whose caches don't reuse the kept caches' ids; `kept_entries` (their
    /// `<pivotCache>` elements) are listed with the written ones.
    pub fn new(reserved: Vec<u32>, kept_entries: String) -> PivotWriter {
        PivotWriter { reserved, kept_entries, ..PivotWriter::default() }
    }

    fn next_cache_id(&mut self) -> u32 {
        loop {
            self.next_id = self.next_id.saturating_add(1);
            if !self.reserved.contains(&self.next_id) || self.next_id == u32::MAX {
                return self.next_id;
            }
        }
    }

    /// Writes the caches of a sheet's PivotTables and adds the sheet's relationships to its
    /// PivotTable parts. Unresolved sources are skipped; exceeding source-work limits fails the save.
    pub fn add_sheet(&mut self, wb: &Workbook, si: usize, out: &mut Out, rels: &mut Rels) -> Result<(), IoError> {
        let Some(sheet) = wb.sheet(si) else { return Ok(()) };
        for (idx, pt) in sheet.pivots.iter().enumerate() {
            let Some(cache) = build_cache(wb, pt, si)? else { continue };
            let n = self.caches.len() as u32 + 1;
            let cache_id = self.next_cache_id();
            let cache_part = format!("xl/pivotCache/pivotCacheDefinition{n}.xml");
            let rec_rid = if let Some((count, xml)) = &cache.records {
                let mut r = Rels::default();
                let rid = r.add("pivotCacheRecords", &format!("pivotCacheRecords{n}.xml"));
                out.part(&format!("xl/pivotCache/_rels/pivotCacheDefinition{n}.xml.rels"), None, r.xml().into_bytes());
                let s = format!("{XML_DECL}<pivotCacheRecords xmlns=\"{NS_MAIN}\" xmlns:r=\"{NS_REL}\" count=\"{count}\">{xml}</pivotCacheRecords>");
                out.part(&format!("xl/pivotCache/pivotCacheRecords{n}.xml"), Some(CT_PIVOT_CACHE_REC), s.into_bytes());
                Some(rid)
            } else {
                None
            };
            // A refresh on open would recompute a Distinct Count field as Count (the file format has
            // no distinct count), so such a PivotTable opens showing the values on the sheet.
            let refresh_on_load = !pt.values.iter().any(|v| v.func == PivotFunc::DistinctCount);
            let xml = cache_xml(&cache, rec_rid.as_deref(), wb.date_system, refresh_on_load);
            out.part(&cache_part, Some(CT_PIVOT_CACHE_DEF), xml.into_bytes());
            self.caches.push((cache_id, format!("pivotCache/pivotCacheDefinition{n}.xml")));
            self.tables += 1;
            let t = self.tables;
            rels.add("pivotTable", &format!("../pivotTables/pivotTable{t}.xml"));
            let mut tr = Rels::default();
            tr.add("pivotCacheDefinition", &format!("../pivotCache/pivotCacheDefinition{n}.xml"));
            out.part(&format!("xl/pivotTables/_rels/pivotTable{t}.xml.rels"), None, tr.xml().into_bytes());
            self.pending.push(Pending { part: format!("xl/pivotTables/pivotTable{t}.xml"), sheet: si, idx, cache_id, cache });
        }
        Ok(())
    }

    /// Adds the workbook relationships to the caches; returns the `<pivotCaches>` element (empty
    /// when there are none).
    pub fn workbook_xml(&self, wb_rels: &mut Rels) -> String {
        if self.caches.is_empty() && self.kept_entries.is_empty() {
            return String::new();
        }
        let mut s = String::from("<pivotCaches>");
        s.push_str(&self.kept_entries);
        for (id, target) in &self.caches {
            let rid = wb_rels.add("pivotCacheDefinition", target);
            let _ = write!(s, "<pivotCache cacheId=\"{id}\" r:id=\"{rid}\"/>");
        }
        s.push_str("</pivotCaches>");
        s
    }

    /// Number formats used by value fields (to be registered in the styles part).
    pub fn number_formats(&self, wb: &Workbook) -> Vec<String> {
        let mut v = Vec::new();
        for p in &self.pending {
            if let Some(pt) = wb.sheet(p.sheet).and_then(|s| s.pivots.get(p.idx)) {
                let fields = pt.rows.iter().chain(pt.columns.iter()).filter_map(|f| f.number_format.as_ref());
                for f in pt.values.iter().filter_map(|v| v.number_format.as_ref()).chain(fields) {
                    if !v.contains(f) {
                        v.push(f.clone());
                    }
                }
            }
        }
        v
    }

    /// Writes the PivotTable parts. `fmt_id` maps a number format code to its styles id.
    pub fn finish(self, wb: &Workbook, out: &mut Out, fmt_id: &dyn Fn(&str) -> Option<u32>) {
        for p in self.pending {
            let Some(pt) = wb.sheet(p.sheet).and_then(|s| s.pivots.get(p.idx)) else { continue };
            let xml = table_xml(pt, p.idx, p.cache_id, &p.cache, fmt_id);
            out.part(&p.part, Some(CT_PIVOT_TABLE), xml.into_bytes());
        }
    }
}

/// A source's declared origin is independent of the smaller rectangle containing its used cells.
struct CacheSource {
    sheet: usize,
    declared: RangeRef,
    scan: RangeRef,
    xml: String,
}

impl CacheSource {
    /// Whole rows and columns retain their declared origin even when the used range starts later.
    fn whole_axis(&self) -> bool {
        self.declared.is_full_cols() || self.declared.is_full_rows()
    }
}

/// Resolves the declared source and the bounded rectangle used to find its nonempty records.
fn resolve_source(wb: &Workbook, text: &str, default_sheet: usize, depth: u32) -> Option<CacheSource> {
    let t = text.trim().trim_start_matches('=').trim();
    if t.is_empty() || depth > 4 {
        return None;
    }
    if let Some((si, ti)) = wb.table(t)
        && let Some(sh) = wb.sheet(si)
        && let Some(tb) = sh.tables.get(ti)
    {
        if !tb.header_row {
            return None;
        }
        let end_row = tb.range.end.row.saturating_sub(tb.totals_row as u32).max(tb.range.start.row);
        let r = RangeRef::new(tb.range.start, CellRef::new(end_row, tb.range.end.col));
        // Table names are sanitized when written; refer by range when this one would change.
        let valid = !tb.name.is_empty()
            && tb.name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
            && tb.name.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && CellRef::parse(&tb.name).is_none();
        let xml = if valid { format!("<worksheetSource name=\"{}\"/>", esc_attr(&tb.name)) } else { range_source_xml(&sh.name, r) };
        return Some(CacheSource { sheet: si, declared: r, scan: r, xml });
    }
    let (sheet, body) = gridcraft_core::split_sheet(t);
    if let Some(r) = RangeRef::parse(body) {
        let si = match &sheet {
            Some(n) => wb.sheet_index(n)?,
            None => default_sheet,
        };
        let sh = wb.sheet(si)?;
        // Bound cache generation, but keep whole-column/row semantics on disk so
        // later refreshes can include data added beyond today's used range.
        let scan = if r.is_full_cols() || r.is_full_rows() { r.intersection(&sh.used_range()?)? } else { r };
        return Some(CacheSource { sheet: si, declared: r, scan, xml: range_source_xml(&sh.name, r) });
    }
    if sheet.is_none()
        && let Some(n) = wb.name(t, default_sheet)
    {
        let mut source = resolve_source(wb, &n.formula.clone(), default_sheet, depth + 1)?;
        if n.scope.is_none() {
            source.xml = format!("<worksheetSource name=\"{}\"/>", esc_attr(&n.name));
        }
        return Some(source);
    }
    None
}

/// Writes a worksheet source with explicit sheet-limit endpoints for whole rows or columns.
fn range_source_xml(sheet: &str, r: RangeRef) -> String {
    let name: String = sheet.chars().take(31).collect();
    // Worksheet sources use cell endpoints, including the sheet limit for a
    // whole axis; the reader restores compact A:F / 1:9 references.
    let reference = if r.is_full_cols() || r.is_full_rows() { format!("{}:{}", r.start.a1(), r.end.a1()) } else { r.a1() };
    format!("<worksheetSource ref=\"{reference}\" sheet=\"{}\"/>", esc_attr(&name))
}

/// The database field named `name`: an exact match first; a name that differs only in its outer
/// spaces (a pivot read from a file that trimmed its fields) matches when exactly one field does.
fn find_db_field(fields: &[CField], name: &str) -> Option<usize> {
    fields.iter().position(|f| f.col.is_some() && same(&f.name, name)).or_else(|| {
        let mut trimmed = fields.iter().enumerate().filter(|(_, f)| f.col.is_some() && same(f.name.trim(), name.trim()));
        let i = trimmed.next().map(|(i, _)| i)?;
        trimmed.next().is_none().then_some(i)
    })
}

/// Use the same database and calculated field lookup when validating and emitting a value.
fn find_value_field(fields: &[CField], name: &str) -> Option<usize> {
    find_db_field(fields, name).or_else(|| fields.iter().position(|f| f.formula.is_some() && same(&f.name, name)))
}

fn header_text(v: &Value) -> String {
    match v {
        Value::Empty => String::new(),
        // Excel names the cache field by the header as it is, spaces included.
        v => Some(label(v)).filter(|t| !t.trim().is_empty()).unwrap_or_default(),
    }
}

/// Keeps field names and offsets relative to the declared source, including unused leading fields.
fn cache_fields(sh: &gridcraft_model::Sheet, source: &CacheSource, last_col: u32, calculated: &[PivotCalcField]) -> (Vec<CField>, HashSet<String>) {
    let origin = source.declared.start;
    let whole_axis = source.whole_axis();
    // If the declared header is above the used range, it is entirely blank. Reserve
    // the names the engine sees on the first used row, but keep that row as data.
    let shifted = source.scan.start.row > origin.row;
    let mut fields: Vec<CField> = Vec::new();
    // Lower-case names taken, and the next suffix for each header (linear for repeated headers).
    let mut taken = HashSet::new();
    let mut next_suffix: HashMap<String, usize> = HashMap::new();
    for (k, c) in (origin.col..=last_col).enumerate() {
        let mut h = header_text(&sh.value(CellRef::new(source.scan.start.row, c)).scalar());
        if h.is_empty() && !whole_axis {
            h = format!("Column{}", k + 1);
        }
        let mut n = h.clone();
        if !h.is_empty() {
            let i = next_suffix.entry(h.to_lowercase()).or_insert(2);
            while !taken.insert(n.to_lowercase()) {
                n = format!("{h}{i}");
                *i += 1;
            }
        }
        fields.push(CField {
            name: n,
            col: Some(k as u32),
            stats: Stats::default(),
            items: vec![],
            index: HashMap::new(),
            itemized: false,
            group: None,
            formula: None,
        });
    }
    // Retain the names the engine can bind before replacing them with padding.
    // Otherwise an input named TRUE could silently turn into a Boolean constant.
    let mut late_headers = HashSet::new();
    if shifted && whole_axis && !calculated.is_empty() {
        late_headers.extend(fields.iter().filter(|f| !f.name.is_empty()).map(|f| f.name.trim().to_ascii_lowercase()));
    }
    // Give real headers (including unique trimmed matches) and calculations first choice.
    // Otherwise an empty A can steal a real "Column1" in C when a whole row is padded.
    if shifted || fields.iter().any(|f| f.name.is_empty()) {
        taken.extend(fields.iter().map(|f| f.name.trim().to_lowercase()));
        taken.extend(calculated.iter().map(|cf| cf.name.trim().to_lowercase()));
        for (k, field) in fields.iter_mut().enumerate().filter(|(_, f)| shifted || f.name.is_empty()) {
            let base = format!("Column{}", k + 1);
            field.name = base.clone();
            let mut suffix = 2;
            while !taken.insert(field.name.to_lowercase()) {
                field.name = format!("{base}_{suffix}");
                suffix += 1;
            }
        }
    }
    (fields, late_headers)
}

/// Refuse a save before adding a field the reader would drop on reopen.
fn check_derived_field_slot(fields: &[CField]) -> Result<(), IoError> {
    if fields.len() >= MAX_CACHE_FIELDS {
        return Err(IoError::TooLarge(format!(
            "PivotTable cache exceeds the {MAX_CACHE_FIELDS}-field limit including calculated and grouped fields"
        )));
    }
    Ok(())
}

fn group_cache_fields(fields: &mut Vec<CField>, axis: &[&PivotField], date_system: DateSystem) -> Result<(), IoError> {
    let find = find_db_field;
    let groupable = |f: &CField| {
        let s = &f.stats;
        s.number
            && !s.text
            && !s.boolean
            && !s.error
            && datetime_from_serial(date_system, s.min).is_some()
            && datetime_from_serial(date_system, s.max).is_some()
    };
    // (base column field, groupings fine → coarse)
    let mut groupings: Vec<(usize, Vec<PivotDateGroup>)> = Vec::new();
    for pf in axis {
        let Some(b) = find(fields, &pf.source_col) else { continue };
        if pf.date_group == PivotDateGroup::None || !fields.get(b).is_some_and(groupable) {
            continue;
        }
        match groupings.iter_mut().find(|(x, _)| *x == b) {
            Some((_, v)) => {
                if !v.contains(&pf.date_group) {
                    v.push(pf.date_group);
                }
            }
            None => groupings.push((b, vec![pf.date_group])),
        }
    }
    let fineness = |g: &PivotDateGroup| match g {
        PivotDateGroup::Days => 0,
        PivotDateGroup::Months => 1,
        PivotDateGroup::Quarters => 2,
        PivotDateGroup::Years => 3,
        PivotDateGroup::None => 4,
    };
    for (b, list) in groupings.iter_mut() {
        list.sort_by_key(fineness);
        let (min, max) = fields.get(*b).map(|f| (f.stats.min, f.stats.max)).unwrap_or((0.0, 0.0));
        let (start, end) = (min.floor(), max.floor() + 1.0);
        let make = |by: PivotDateGroup| Group { by, base: *b, par: None, start, end, items: group_items(date_system, by, start, end) };
        let mut prev = *b;
        for (k, by) in list.iter().enumerate() {
            if k == 0 {
                if let Some(f) = fields.get_mut(*b) {
                    f.group = Some(make(*by));
                }
                continue;
            }
            check_derived_field_slot(fields)?;
            let new = fields.len();
            let caption = group_caption(*by);
            let mut n = caption.to_string();
            let mut i = 2;
            while fields.iter().any(|f| same(&f.name, &n)) {
                n = format!("{caption}{i}");
                i += 1;
            }
            if let Some(g) = fields.get_mut(prev).and_then(|f| f.group.as_mut()) {
                g.par = Some(new);
            }
            fields.push(CField {
                name: n,
                col: None,
                stats: Stats::default(),
                items: vec![],
                index: HashMap::new(),
                itemized: false,
                group: Some(make(*by)),
                formula: None,
            });
            prev = new;
        }
    }
    Ok(())
}

/// When the first used row is below the declared header, its labels become data.
/// Check every emitted calculation against the final cache so forward references work
/// and a chain of calculations cannot hide a missing source field.
fn check_calculated_inputs(fields: &[CField], late_headers: &HashSet<String>, pivot: &str, header_row: u32) -> Result<(), IoError> {
    let names: HashSet<_> = fields.iter().filter(|f| f.col.is_some() || f.formula.is_some()).map(|f| f.name.trim().to_lowercase()).collect();
    let is_late = |name: &str| late_headers.contains(&name.trim().to_ascii_lowercase());
    let lookup = |name: &str| (is_late(name) || names.contains(&name.trim().to_lowercase())).then(|| name.to_owned());
    for field in fields {
        let Some(formula) = &field.formula else { continue };
        let invalid = |error: String| {
            IoError::Format(format!(
                "PivotTable \"{pivot}\" cannot save calculated field \"{}\". {error} Check header row {header_row} of the source range.",
                field.name
            ))
        };
        let compiled = gridcraft_formula::pivot_calc::compile(formula, &lookup).map_err(invalid)?;
        if let Some(name) = compiled.refs.iter().find(|name| is_late(name)) {
            return Err(invalid(format!("Missing source field '{name}'.")));
        }
    }
    Ok(())
}

/// Build fields from the declared origin and records from the used scan, within cache limits.
/// An unresolved source yields no cache; a source-work overflow instead fails the whole save.
fn build_cache(wb: &Workbook, pt: &PivotTable, pivot_sheet: usize) -> Result<Option<Cache>, IoError> {
    let Some(source) = resolve_source(wb, &pt.source, pivot_sheet, 0) else { return Ok(None) };
    let origin = source.declared.start;
    // Whole rows have no fixed last field: retain today's rightmost used column, but never
    // move the first field or header row. Whole columns retain their complete declared width.
    let last_col = if source.declared.is_full_rows() && !source.declared.is_full_cols() { source.scan.end.col } else { source.declared.end.col };
    let width = u64::from(last_col.saturating_sub(origin.col)).saturating_add(1);
    let first_row = source.scan.start.row.max(origin.row.saturating_add(1));
    let data_rows = u64::from(source.scan.end.row).saturating_add(1).saturating_sub(u64::from(first_row));
    // Include padded fields in the existing source-work limit before allocating or reading.
    // Empty rows before the used range require no visits; the declared header still does.
    let source_cells = width.saturating_mul(data_rows.saturating_add(1));
    if source_cells > MAX_SOURCE_CELLS {
        return Err(IoError::TooLarge(format!(
            "PivotTable \"{}\" cache needs {source_cells} source cells, exceeding the {MAX_SOURCE_CELLS}-cell limit",
            pt.name
        )));
    }
    let Some(sh) = wb.sheet(source.sheet) else { return Ok(None) };
    let whole_axis = source.whole_axis();
    let (mut fields, late_headers) = cache_fields(sh, &source, last_col, &pt.calculated_fields);
    // The engine can read a whole-axis source starting at a later used row. The cache
    // must keep its declared header row, so never silently omit an unmatched selection.
    let missing_field = |name: &str| {
        IoError::Format(format!("PivotTable \"{}\" cannot save field \"{name}\". Check header row {} of the source range.", pt.name, origin.row + 1))
    };

    // Records (rows that aren't entirely blank), read once.
    let mut rows: Vec<u32> = Vec::new();
    for row in first_row..=source.scan.end.row {
        let blank = (source.scan.start.col..=source.scan.end.col).all(|c| sh.value(CellRef::new(row, c)).scalar().is_empty());
        if !blank {
            rows.push(row);
        }
    }
    for &row in &rows {
        for f in fields.iter_mut() {
            let c = origin.col + f.col.unwrap_or(0);
            f.stats.add(&sh.value(CellRef::new(row, c)).scalar());
        }
    }

    // Which fields are on an axis, and how dates are grouped: per base column, the base field
    // takes the finest grouping and coarser ones become extra (non-database) fields chained
    // through `par`, as Excel lays them out.
    let axis: Vec<&PivotField> = pt.rows.iter().chain(pt.columns.iter()).collect();
    group_cache_fields(&mut fields, &axis, wb.date_system)?;
    let mut axis_map: Vec<Option<usize>> = Vec::with_capacity(axis.len());
    for pf in &axis {
        let Some(b) = find_db_field(&fields, &pf.source_col) else {
            if whole_axis {
                return Err(missing_field(&pf.source_col));
            }
            axis_map.push(None);
            continue;
        };
        let grouped = fields.iter().position(|f| f.group.as_ref().is_some_and(|g| g.base == b && g.by == pf.date_group));
        match grouped {
            Some(i) if pf.date_group != PivotDateGroup::None => axis_map.push(Some(i)),
            _ => {
                if let Some(f) = fields.get_mut(b)
                    && f.group.is_none()
                {
                    f.itemized = true;
                }
                axis_map.push(Some(b));
            }
        }
    }
    // Page fields (filters not on an axis) need items too.
    for f in &pt.filters {
        let on_axis = axis.iter().any(|a| same(&a.source_col, &f.source_col));
        if on_axis {
            continue;
        }
        if let Some(cf) = find_db_field(&fields, &f.source_col).and_then(|i| fields.get_mut(i)) {
            cf.itemized = true;
        } else if whole_axis {
            return Err(missing_field(&f.source_col));
        }
    }
    for f in fields.iter_mut() {
        if f.group.is_some() {
            f.itemized = false;
        } else if f.col.is_some() && (f.stats.text || f.stats.boolean || f.stats.error) {
            f.itemized = true;
        }
    }
    // Shared items, in order of first appearance.
    for &row in &rows {
        for f in fields.iter_mut().filter(|f| f.itemized) {
            let c = origin.col + f.col.unwrap_or(0);
            let v = sh.value(CellRef::new(row, c)).scalar();
            let k = key(&v);
            if !f.index.contains_key(&k) && f.items.len() < MAX_ITEMS {
                f.index.insert(k, f.items.len() as u32);
                f.items.push(v);
            }
        }
    }
    // Records snapshot.
    let db_fields = fields.iter().filter(|f| f.col.is_some()).count() as u64;
    let records = if (rows.len() as u64).saturating_mul(db_fields) <= MAX_RECORD_CELLS {
        let mut s = String::new();
        for &row in &rows {
            s.push_str("<r>");
            for f in fields.iter().filter(|f| f.col.is_some()) {
                let c = origin.col + f.col.unwrap_or(0);
                let v = sh.value(CellRef::new(row, c)).scalar();
                if f.itemized {
                    match f.index.get(&key(&v)) {
                        Some(i) => {
                            let _ = write!(s, "<x v=\"{i}\"/>");
                        }
                        None => s.push_str(&item_xml(&v, wb.date_system, false)),
                    }
                } else {
                    s.push_str(&item_xml(&v, wb.date_system, f.group.is_some()));
                }
            }
            s.push_str("</r>");
        }
        Some((rows.len() as u64, s))
    } else {
        None
    };
    // Calculated fields come after the database and grouping fields.
    for cf in &pt.calculated_fields {
        let f = cf.formula.trim();
        let f = f.strip_prefix('=').unwrap_or(f).trim();
        if cf.name.trim().is_empty() || f.is_empty() || fields.iter().any(|x| same(&x.name, &cf.name)) {
            continue;
        }
        check_derived_field_slot(&fields)?;
        fields.push(CField {
            name: cf.name.clone(),
            col: None,
            stats: Stats::default(),
            items: vec![],
            index: HashMap::new(),
            itemized: false,
            group: None,
            formula: Some(f.to_string()),
        });
    }
    if whole_axis && let Some(v) = pt.values.iter().find(|v| find_value_field(&fields, &v.source_col).is_none()) {
        return Err(missing_field(&v.source_col));
    }
    if whole_axis && source.scan.start.row > origin.row && !pt.calculated_fields.is_empty() {
        check_calculated_inputs(&fields, &late_headers, &pt.name, origin.row + 1)?;
    }
    Ok(Some(Cache { fields, axis_map, source_xml: source.xml, records }))
}

fn group_items(sys: DateSystem, by: PivotDateGroup, start: f64, end: f64) -> Vec<String> {
    let mut v = vec![format!("<{}", mdy(sys, start))];
    match by {
        PivotDateGroup::Years => {
            let y0 = datetime_from_serial(sys, start).map(|d| d.year).unwrap_or(1900);
            let y1 = datetime_from_serial(sys, end - 1.0).map(|d| d.year).unwrap_or(y0).max(y0);
            for y in y0..=y1.min(y0 + 10_000) {
                v.push(y.to_string());
            }
        }
        PivotDateGroup::Quarters => v.extend((1..=4).map(|q| format!("Qtr{q}"))),
        PivotDateGroup::Months => v.extend(MONTHS.iter().map(ToString::to_string)),
        PivotDateGroup::Days | PivotDateGroup::None => {
            const DAYS: [u32; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
            for (m, n) in MONTHS.iter().zip(DAYS) {
                for d in 1..=n {
                    v.push(format!("{d}-{m}"));
                }
            }
        }
    }
    v.push(format!(">{}", mdy(sys, end)));
    v
}

/// A cache value element (`<n>`, `<s>`, `<m>`…); `date` writes numbers as `<d>`.
fn item_xml(v: &Value, sys: DateSystem, date: bool) -> String {
    match v {
        Value::Empty => "<m/>".into(),
        Value::Number(n) => {
            if date && let Some(d) = iso(sys, *n) {
                return format!("<d v=\"{d}\"/>");
            }
            format!("<n v=\"{}\"/>", crate::xml::num(*n))
        }
        Value::Text(t) => format!("<s v=\"{}\"/>", esc_attr(t)),
        Value::Bool(b) => format!("<b v=\"{}\"/>", u8::from(*b)),
        Value::Error(e) => format!("<e v=\"{}\"/>", esc_attr(e.as_str())),
        Value::Array(_) => item_xml(&v.scalar(), sys, date),
    }
}

fn cache_xml(c: &Cache, records_rid: Option<&str>, sys: DateSystem, refresh_on_load: bool) -> String {
    let mut s = format!("{XML_DECL}<pivotCacheDefinition xmlns=\"{NS_MAIN}\" xmlns:r=\"{NS_REL}\"");
    match (records_rid, &c.records) {
        (Some(rid), Some((count, _))) => {
            let _ = write!(s, " r:id=\"{rid}\" recordCount=\"{count}\"");
        }
        _ => s.push_str(" saveData=\"0\""),
    }
    if refresh_on_load {
        s.push_str(" refreshOnLoad=\"1\"");
    }
    s.push_str(" refreshedBy=\"GridCraft\" createdVersion=\"6\" refreshedVersion=\"6\" minRefreshableVersion=\"3\">");
    let _ = write!(s, "<cacheSource type=\"worksheet\">{}</cacheSource>", c.source_xml);
    let _ = write!(s, "<cacheFields count=\"{}\">", c.fields.len());
    for f in &c.fields {
        let fmt = if f.group.is_some() { 14 } else { 0 };
        let _ = write!(s, "<cacheField name=\"{}\" numFmtId=\"{fmt}\"", esc_attr(&f.name));
        if let Some(formula) = &f.formula {
            let _ = write!(s, " formula=\"{}\"", esc_attr(formula));
        }
        if f.col.is_none() {
            s.push_str(" databaseField=\"0\"");
        }
        s.push('>');
        let st = &f.stats;
        if f.col.is_some() {
            s.push_str("<sharedItems");
            if let Some(g) = &f.group {
                s.push_str(" containsSemiMixedTypes=\"0\" containsNonDate=\"0\" containsDate=\"1\" containsString=\"0\"");
                if st.blank {
                    s.push_str(" containsBlank=\"1\"");
                }
                if let (Some(a), Some(b)) = (iso(sys, st.min), iso(sys, st.max)) {
                    let _ = write!(s, " minDate=\"{a}\" maxDate=\"{b}\"");
                }
                let _ = g;
            } else {
                if !st.strings() && !st.blank {
                    s.push_str(" containsSemiMixedTypes=\"0\"");
                }
                if !st.strings() {
                    s.push_str(" containsString=\"0\"");
                }
                if st.blank {
                    s.push_str(" containsBlank=\"1\"");
                }
                if st.kinds() > 1 {
                    s.push_str(" containsMixedTypes=\"1\"");
                }
                if st.number {
                    s.push_str(" containsNumber=\"1\"");
                    if !st.non_int {
                        s.push_str(" containsInteger=\"1\"");
                    }
                    let _ = write!(s, " minValue=\"{}\" maxValue=\"{}\"", crate::xml::num(st.min), crate::xml::num(st.max));
                }
                if st.long {
                    s.push_str(" longText=\"1\"");
                }
            }
            if f.itemized {
                let _ = write!(s, " count=\"{}\">", f.items.len());
                for v in &f.items {
                    s.push_str(&item_xml(v, sys, false));
                }
                s.push_str("</sharedItems>");
            } else {
                s.push_str("/>");
            }
        }
        if let Some(g) = &f.group {
            s.push_str("<fieldGroup");
            if let Some(p) = g.par {
                let _ = write!(s, " par=\"{p}\"");
            }
            let _ = write!(s, " base=\"{}\">", g.base);
            let _ = write!(s, "<rangePr groupBy=\"{}\"", group_by_name(g.by));
            if let (Some(a), Some(b)) = (iso(sys, g.start), iso(sys, g.end)) {
                let _ = write!(s, " startDate=\"{a}\" endDate=\"{b}\"");
            }
            let _ = write!(s, "/><groupItems count=\"{}\">", g.items.len());
            for it in &g.items {
                let _ = write!(s, "<s v=\"{}\"/>", esc_attr(it));
            }
            s.push_str("</groupItems></fieldGroup>");
        }
        s.push_str("</cacheField>");
    }
    s.push_str("</cacheFields></pivotCacheDefinition>");
    s
}

/// A field's `<items>` order (cache item indexes): its manual order when it isn't auto-sorted
/// (unlisted items after), else cache order.
fn written_order(labels: &[String], af: Option<&PivotField>) -> Vec<usize> {
    let mut order: Vec<usize> = (0..labels.len()).collect();
    if let Some(af) = af.filter(|f| f.sort == PivotSort::None && !f.item_order.is_empty()) {
        let mut rank: HashMap<String, usize> = HashMap::with_capacity(af.item_order.len());
        for (r, o) in af.item_order.iter().enumerate() {
            rank.entry(o.to_lowercase()).or_insert(r);
        }
        order.sort_by_cached_key(|x| labels.get(*x).and_then(|l| rank.get(&l.to_lowercase()).copied()).unwrap_or(usize::MAX));
    }
    order
}

struct PivotTableLayout<'a> {
    row_fields: Vec<usize>,
    column_fields: Vec<usize>,
    hidden_fields: HashMap<usize, &'a PivotFilter>,
    page_fields: Vec<(usize, &'a PivotFilter)>,
    values: Vec<(usize, &'a PivotValue)>,
}

fn table_xml(pt: &PivotTable, idx: usize, cache_id: u32, c: &Cache, fmt_id: &dyn Fn(&str) -> Option<u32>) -> String {
    let find_db = |name: &str| find_db_field(&c.fields, name);
    let row_fields: Vec<usize> = c.axis_map.iter().take(pt.rows.len()).filter_map(|x| *x).collect();
    let column_fields: Vec<usize> = c.axis_map.iter().skip(pt.rows.len()).filter_map(|x| *x).collect();
    // Filters: on an axis field → hidden items there; otherwise a page field.
    let mut hidden: HashMap<usize, &PivotFilter> = HashMap::new();
    let mut pages: Vec<(usize, &PivotFilter)> = Vec::new();
    for f in &pt.filters {
        let axis_pos = pt.rows.iter().chain(pt.columns.iter()).position(|a| same(&a.source_col, &f.source_col));
        match axis_pos {
            Some(p) => {
                if let Some(Some(i)) = c.axis_map.get(p) {
                    hidden.insert(*i, f);
                }
            }
            None => {
                if let Some(i) = find_db(&f.source_col)
                    && !pages.iter().any(|(j, _)| *j == i)
                {
                    pages.push((i, f));
                    hidden.insert(i, f);
                }
            }
        }
    }
    let values: Vec<(usize, &PivotValue)> = pt.values.iter().filter_map(|v| find_value_field(&c.fields, &v.source_col).map(|i| (i, v))).collect();
    let layout = PivotTableLayout { row_fields, column_fields, hidden_fields: hidden, page_fields: pages, values };

    let compact = pt.layout == PivotLayout::Compact;
    let name = if pt.name.trim().is_empty() { format!("PivotTable{}", idx + 1) } else { pt.name.clone() };
    let mut s = format!(
        "{XML_DECL}<pivotTableDefinition xmlns=\"{NS_MAIN}\" name=\"{}\" cacheId=\"{cache_id}\" applyNumberFormats=\"0\" applyBorderFormats=\"0\" applyFontFormats=\"0\" applyPatternFormats=\"0\" applyAlignmentFormats=\"0\" applyWidthHeightFormats=\"1\" dataCaption=\"{}\"",
        esc_attr(&name),
        esc_attr(pt.data_caption.as_deref().unwrap_or("Values"))
    );
    if let Some(c) = &pt.grand_total_caption {
        let _ = write!(s, " grandTotalCaption=\"{}\"", esc_attr(c));
    }
    if let Some(c) = &pt.empty_caption {
        let _ = write!(s, " missingCaption=\"{}\"", esc_attr(c));
    }
    s.push_str(" updatedVersion=\"6\" minRefreshableVersion=\"3\" useAutoFormatting=\"1\" itemPrintTitles=\"1\" createdVersion=\"6\" indent=\"0\"");
    match pt.layout {
        PivotLayout::Compact => s.push_str(" outline=\"1\" outlineData=\"1\""),
        PivotLayout::Outline => s.push_str(" compact=\"0\" compactData=\"0\" outline=\"1\" outlineData=\"1\""),
        PivotLayout::Tabular => s.push_str(" compact=\"0\" compactData=\"0\""),
    }
    if pt.values_on_rows {
        s.push_str(" dataOnRows=\"1\"");
    }
    if !pt.show_headers {
        s.push_str(" showHeaders=\"0\"");
    }
    if !pt.enable_show_details {
        s.push_str(" enableDrill=\"0\"");
    }
    // `rowGrandTotals` is the grand total row below the report (Excel's "On for Columns"),
    // `colGrandTotals` the grand total column at its right ("On for Rows").
    if !pt.grand_totals_cols {
        s.push_str(" rowGrandTotals=\"0\"");
    }
    if !pt.grand_totals_rows {
        s.push_str(" colGrandTotals=\"0\"");
    }
    s.push_str(" multipleFieldFilters=\"0\"");
    if pt.classic_layout {
        s.push_str(" gridDropZones=\"1\"");
    }
    if let Some(c) = &pt.row_header_caption {
        let _ = write!(s, " rowHeaderCaption=\"{}\"", esc_attr(c));
    }
    if let Some(c) = &pt.col_header_caption {
        let _ = write!(s, " colHeaderCaption=\"{}\"", esc_attr(c));
    }
    s.push('>');

    // Location: the body (report filters sit above it).
    let a = pt.anchor;
    let end = pt.last_range.map(|r| r.end).unwrap_or(a);
    let loc = RangeRef::new(a, CellRef::new(end.row.max(a.row), end.col.max(a.col)));
    let k = layout.values.len();
    // Σ Values (two or more value fields): its index among the written fields of its axis.
    let (row_map, _) = c.axis_map.split_at(pt.rows.len().min(c.axis_map.len()));
    let values_at = |map: &[Option<usize>], n: usize| pt.values_position.map_or(n, |p| map.iter().take(p).filter(|x| x.is_some()).count());
    let row_values = (k > 1 && pt.values_on_rows).then(|| values_at(row_map, layout.row_fields.len()));
    // In Columns Σ Values comes after the last field: the column layout doesn't place it elsewhere.
    let col_values = (k > 1 && !pt.values_on_rows).then_some(layout.column_fields.len());
    // The engine shows the Values row and the classic caption row only with field headers on.
    let values_row = layout.column_fields.is_empty()
        && !compact
        && pt.show_headers
        && ((col_values.is_some() && pt.show_values_row) || (k == 1 && pt.classic_layout));
    let first_data_row = if layout.column_fields.is_empty() {
        1 + usize::from(values_row)
    } else {
        1 + layout.column_fields.len() + usize::from(col_values.is_some())
    };
    let row_levels = layout.row_fields.len() + usize::from(row_values.is_some());
    let first_data_col = if row_levels == 0 && layout.column_fields.is_empty() {
        0
    } else if compact {
        1
    } else {
        row_levels.max(1)
    };
    // Two or more value fields in Columns alone: Excel 365 adds a `Values` caption row
    // when field headers are shown. Page-filter layouts retain their classic header row
    // unless the table explicitly hides the Values row.
    let hide_values_row =
        col_values.is_some() && layout.column_fields.is_empty() && (layout.page_fields.is_empty() || !pt.show_values_row) && pt.show_headers;
    let first_header_row = usize::from(!hide_values_row);
    let _ = write!(
        s,
        "<location ref=\"{}\" firstHeaderRow=\"{first_header_row}\" firstDataRow=\"{first_data_row}\" firstDataCol=\"{first_data_col}\"",
        loc.a1()
    );
    if !layout.page_fields.is_empty() {
        let _ = write!(s, " rowPageCount=\"{}\" colPageCount=\"1\"", layout.page_fields.len());
    }
    s.push_str("/>");

    write_pivot_fields(&mut s, pt, c, &layout, fmt_id);
    axis_fields_xml(&mut s, "rowFields", &layout.row_fields, row_values);
    axis_fields_xml(&mut s, "colFields", &layout.column_fields, col_values);
    write_page_fields(&mut s, c, &layout);
    write_data_fields(&mut s, c, &layout, fmt_id);
    s.push_str("<pivotTableStyleInfo");
    if !pt.style.is_empty() {
        let _ = write!(s, " name=\"{}\"", esc_attr(&pt.style));
    }
    s.push_str(" showRowHeaders=\"1\" showColHeaders=\"1\" showRowStripes=\"0\" showColStripes=\"0\" showLastColumn=\"1\"/>");
    let overridden = pt.rows.iter().chain(&pt.columns).any(|f| f.subtotal.is_some_and(|own| own != pt.subtotals));
    if !pt.show_values_row || overridden {
        s.push_str("<extLst>");
        if !pt.show_values_row {
            let _ = write!(s, "<ext uri=\"{EXT_X14_TABLE}\" xmlns:x14=\"{NS_X14}\"><x14:pivotTableDefinition hideValuesRow=\"1\"/></ext>");
        }
        if overridden {
            let _ = write!(
                s,
                "<ext uri=\"{EXT_XPDL_TABLE}\" xmlns:xpdl=\"{NS_XPDL}\"><xpdl:pivotTableDefinition16 EnabledSubtotalsDefault=\"{}\"/></ext>",
                u8::from(pt.subtotals)
            );
        }
        s.push_str("</extLst>");
    }
    s.push_str("</pivotTableDefinition>");
    s
}

fn axis_field<'a>(pt: &'a PivotTable, c: &Cache, i: usize) -> Option<&'a PivotField> {
    let p = c.axis_map.iter().position(|x| *x == Some(i))?;
    pt.rows.iter().chain(pt.columns.iter()).nth(p)
}

fn write_pivot_fields(s: &mut String, pt: &PivotTable, c: &Cache, layout: &PivotTableLayout<'_>, fmt_id: &dyn Fn(&str) -> Option<u32>) {
    let vals = &layout.values;
    let _ = write!(s, "<pivotFields count=\"{}\">", c.fields.len());
    for (i, f) in c.fields.iter().enumerate() {
        s.push_str("<pivotField");
        let axis = if layout.row_fields.contains(&i) {
            Some("axisRow")
        } else if layout.column_fields.contains(&i) {
            Some("axisCol")
        } else if layout.page_fields.iter().any(|(j, _)| *j == i) {
            Some("axisPage")
        } else {
            None
        };
        if let Some(ax) = axis {
            let _ = write!(s, " axis=\"{ax}\"");
        }
        if layout.values.iter().any(|(j, _)| *j == i) {
            s.push_str(" dataField=\"1\"");
        }
        if f.formula.is_some() {
            s.push_str(" dragToRow=\"0\" dragToCol=\"0\" dragToPage=\"0\"");
        }
        match pt.layout {
            PivotLayout::Compact => {}
            PivotLayout::Outline => s.push_str(" compact=\"0\""),
            PivotLayout::Tabular => s.push_str(" compact=\"0\" outline=\"0\""),
        }
        if f.group.is_some() {
            s.push_str(" numFmtId=\"14\"");
        } else if let Some(id) = axis_field(pt, c, i).and_then(|f| f.number_format.as_deref()).and_then(fmt_id) {
            let _ = write!(s, " numFmtId=\"{id}\"");
        }
        let filter = layout.hidden_fields.get(&i).copied();
        let labels = f.item_labels();
        let is_page = axis == Some("axisPage");
        // Hidden items; never hide every item (a field needs one visible item).
        let mut hide: Vec<bool> = match filter.and_then(|f| f.selected.as_ref()) {
            Some(sel) if !(is_page && sel.len() == 1) => labels.iter().map(|l| !sel.iter().any(|x| same(x, l))).collect(),
            _ => vec![false; labels.len()],
        };
        if !hide.is_empty() && hide.iter().all(|h| *h) {
            hide.iter_mut().for_each(|h| *h = false);
        }
        if is_page && hide.iter().any(|h| *h) {
            s.push_str(" multipleItemSelectionAllowed=\"1\"");
        }
        s.push_str(" showAll=\"0\"");
        let af = axis_field(pt, c, i);
        if let Some(af) = af {
            match af.sort {
                PivotSort::Asc => s.push_str(" sortType=\"ascending\""),
                PivotSort::Desc => s.push_str(" sortType=\"descending\""),
                PivotSort::None => {}
            }
            if let Some(c) = &af.caption {
                let _ = write!(s, " name=\"{}\"", esc_attr(c));
            }
        }
        let subtotals = af.and_then(|f| f.subtotal).unwrap_or(pt.subtotals);
        if !subtotals {
            s.push_str(" defaultSubtotal=\"0\"");
        }
        if !pt.subtotals_top {
            s.push_str(" subtotalTop=\"0\"");
        }
        if axis.is_some() {
            let collapsed: &[String] = af.map(|f| f.collapsed_items.as_slice()).unwrap_or(&[]);
            let captions: &[(String, String)] = af.map(|f| f.item_captions.as_slice()).unwrap_or(&[]);
            // Items in display order: the manual order (unlisted items after), else cache order.
            let order = written_order(&labels, af);
            let count = labels.len() + usize::from(subtotals);
            let _ = write!(s, "><items count=\"{count}\">");
            for x in order {
                let Some(l) = labels.get(x) else { continue };
                let _ = write!(s, "<item");
                if let Some((_, n)) = captions.iter().find(|(il, _)| same(il, l)) {
                    let _ = write!(s, " n=\"{}\"", esc_attr(n));
                }
                let _ = write!(s, " x=\"{x}\"");
                if hide.get(x).copied().unwrap_or(false) {
                    s.push_str(" h=\"1\"");
                }
                if collapsed.iter().any(|cl| same(cl, l)) {
                    s.push_str(" sd=\"0\"");
                }
                s.push_str("/>");
            }
            if subtotals {
                s.push_str("<item t=\"default\"/>");
            }
            s.push_str("</items>");
            // Sort by a value field: the scope references the Values field's data item, then
            // the other axis's items it takes the values from (index into their `<items>`), as
            // the engine resolves them: outer field first, up to the first field it doesn't
            // name; none when it names an item that isn't there (the grand total).
            write_auto_sort_scope(s, pt, c, vals, af);
            if af.is_some_and(|f| f.repeat_labels) {
                let _ =
                    write!(s, "<extLst><ext uri=\"{EXT_X14_FIELD}\" xmlns:x14=\"{NS_X14}\"><x14:pivotField fillDownLabels=\"1\"/></ext></extLst>");
            }
            s.push_str("</pivotField>");
        } else {
            s.push_str("/>");
        }
    }
    s.push_str("</pivotFields>");
}

fn write_auto_sort_scope(s: &mut String, pt: &PivotTable, c: &Cache, vals: &[(usize, &PivotValue)], af: Option<&PivotField>) {
    let Some(d) =
        af.filter(|f| f.sort != PivotSort::None).and_then(|f| f.sort_by.as_deref()).and_then(|n| vals.iter().position(|(_, v)| same(&v.name, n)))
    else {
        return;
    };
    let mut refs = vec![(VALUES_FIELD.to_string(), d)];
    if let Some(af) = af {
        let on_rows = pt.rows.iter().any(|r| std::ptr::eq(r, af));
        let (others, base) = if on_rows { (&pt.columns, pt.rows.len()) } else { (&pt.rows, 0) };
        for (q, o) in others.iter().enumerate() {
            // A field without a source column isn't on the axis (the engine skips it too).
            let Some(j) = c.axis_map.get(base + q).copied().flatten() else { continue };
            let Some(e) = af.sort_scope.iter().find(|e| e.is_of(o)) else { break };
            let labels = c.fields.get(j).map(CField::item_labels).unwrap_or_default();
            match written_order(&labels, Some(o)).iter().position(|x| labels.get(*x).is_some_and(|l| same(l, &e.item))) {
                Some(pos) => refs.push((j.to_string(), pos)),
                None => {
                    refs.truncate(1);
                    break;
                }
            }
        }
    }
    let _ = write!(s, "<autoSortScope><pivotArea dataOnly=\"0\" outline=\"0\" fieldPosition=\"0\"><references count=\"{}\">", refs.len());
    for (field, x) in &refs {
        let _ = write!(s, "<reference field=\"{field}\" count=\"1\" selected=\"0\"><x v=\"{x}\"/></reference>");
    }
    s.push_str("</references></pivotArea></autoSortScope>");
}

fn write_page_fields(s: &mut String, c: &Cache, layout: &PivotTableLayout<'_>) {
    if layout.page_fields.is_empty() {
        return;
    }
    let _ = write!(s, "<pageFields count=\"{}\">", layout.page_fields.len());
    for (i, filter) in &layout.page_fields {
        let _ = write!(s, "<pageField fld=\"{i}\"");
        if let Some(selected) = &filter.selected
            && selected.len() == 1
            && let Some(one) = selected.first()
            && let Some(x) = c.fields.get(*i).and_then(|field| field.item_labels().iter().position(|label| same(label, one)))
        {
            let _ = write!(s, " item=\"{x}\"");
        }
        s.push_str(" hier=\"-1\"/>");
    }
    s.push_str("</pageFields>");
}

fn write_data_fields(s: &mut String, c: &Cache, layout: &PivotTableLayout<'_>, fmt_id: &dyn Fn(&str) -> Option<u32>) {
    if layout.values.is_empty() {
        return;
    }
    let _ = write!(s, "<dataFields count=\"{}\">", layout.values.len());
    let mut used: Vec<String> = Vec::new();
    for (i, value) in &layout.values {
        let base = if value.name.trim().is_empty() {
            format!("{} of {}", func_caption(value.func), c.fields.get(*i).map(|f| f.name.as_str()).unwrap_or(""))
        } else {
            value.name.clone()
        };
        let mut name = base.clone();
        let mut suffix = 2;
        while used.iter().any(|existing| same(existing, &name)) {
            name = format!("{base}{suffix}");
            suffix += 1;
        }
        used.push(name.clone());
        let _ = write!(s, "<dataField name=\"{}\" fld=\"{i}\"", esc_attr(&name));
        if value.func != PivotFunc::Sum {
            let _ = write!(s, " subtotal=\"{}\"", func_name(value.func));
        }
        let base_field = layout.row_fields.first().or(layout.column_fields.first()).copied().unwrap_or(0);
        match value.show_as {
            PivotShowAs::Normal => s.push_str(" baseField=\"0\" baseItem=\"0\""),
            PivotShowAs::PercentOfGrandTotal => s.push_str(" showDataAs=\"percentOfTotal\" baseField=\"0\" baseItem=\"0\""),
            PivotShowAs::PercentOfColumnTotal => s.push_str(" showDataAs=\"percentOfCol\" baseField=\"0\" baseItem=\"0\""),
            PivotShowAs::PercentOfRowTotal => s.push_str(" showDataAs=\"percentOfRow\" baseField=\"0\" baseItem=\"0\""),
            PivotShowAs::RunningTotal => {
                let _ = write!(s, " showDataAs=\"runTotal\" baseField=\"{base_field}\" baseItem=\"0\"");
            }
            PivotShowAs::Rank => {
                let _ = write!(s, " baseField=\"{base_field}\" baseItem=\"0\"");
            }
        }
        if let Some(id) = value.number_format.as_deref().and_then(fmt_id) {
            let _ = write!(s, " numFmtId=\"{id}\"");
        }
        let mut ext = String::new();
        if value.show_as == PivotShowAs::Rank {
            let _ = write!(ext, "<ext uri=\"{EXT_X14_DATA_FIELD}\" xmlns:x14=\"{NS_X14}\"><x14:dataField pivotShowAs=\"rankDescending\"/></ext>");
        }
        if value.func == PivotFunc::DistinctCount {
            let _ = write!(ext, "<ext uri=\"{EXT_GC_DATA_FIELD}\" xmlns:gc=\"{NS_GC}\"><gc:summary func=\"distinctCount\"/></ext>");
        }
        if ext.is_empty() {
            s.push_str("/>");
        } else {
            let _ = write!(s, "><extLst>{ext}</extLst></dataField>");
        }
    }
    s.push_str("</dataFields>");
}

/// `<rowFields>`/`<colFields>`: the axis's cache field indices, with Σ Values (`-2`) at `values_at`.
fn axis_fields_xml(s: &mut String, tag: &str, idx: &[usize], values_at: Option<usize>) {
    let n = idx.len() + usize::from(values_at.is_some());
    if n == 0 {
        return;
    }
    let _ = write!(s, "<{tag} count=\"{n}\">");
    for (j, i) in idx.iter().enumerate() {
        if values_at == Some(j) {
            s.push_str("<field x=\"-2\"/>");
        }
        let _ = write!(s, "<field x=\"{i}\"/>");
    }
    if values_at.is_some_and(|p| p >= idx.len()) {
        s.push_str("<field x=\"-2\"/>");
    }
    let _ = write!(s, "</{tag}>");
}

// ================================================================ reading
