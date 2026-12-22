//! Reading the workbook part and everything hanging off it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gridcraft_core::{DateSystem, RangeRef};
use gridcraft_model::{
    CalcMode, CellPicture, DefinedName, PhoneticString, Sheet, ShowObjects, Style, StyleId, StyleTable, Visibility, Workbook, WorkbookView,
};

use crate::package::{Package, Rel};
use crate::styles::{StylesIn, read_styles};
use crate::xml::{self, El};
use crate::{IoError, ReadReport};

/// State shared while reading one package.
pub struct Ctx<'a> {
    pub pkg: Package<'a>,
    /// The workbook bytes, for an optional scan whose read budget must stay separate.
    pub source: &'a [u8],
    /// An isolated package for optional InkML reads: their failures cannot exhaust the primary
    /// package's decompression allowance for fallback pictures and required parts.
    pub optional_scan: Option<craft_opc::LazyPackage<'a>>,
    pub report: ReadReport,
    /// The shared strings by index, `None` for a string that lost all its text at the element cap:
    /// a cell using it reads as one naming a string the table doesn't hold.
    pub sst: Vec<Option<Arc<str>>>,
    /// The shared strings longer than Excel allows in a cell, by index: a sheet counts each cell
    /// it reads that uses one, without scanning the text again.
    pub long_strings: std::collections::HashSet<usize>,
    /// Phonetic (furigana) data of the shared strings, one entry per base text.
    pub phonetics: Vec<PhoneticString>,
    /// Cell format index → model style.
    pub xf_map: Vec<StyleId>,
    pub dxfs: Vec<Style>,
    pub palette: Vec<u32>,
    pub date_system: DateSystem,
    pub styles: StyleTable,
    /// Threaded-comment person id → display name.
    pub persons: std::collections::HashMap<String, String>,
    pub next_id: u32,
    /// Custom number formats from the styles part, by id.
    pub num_fmts: std::collections::HashMap<u32, String>,
    /// Value metadata blocks, indexed by the worksheet's one-based `vm` attribute.
    pub cell_pictures: Vec<Option<Arc<CellPicture>>>,
    /// x14 conditional-format ids of the current sheet's data bars, with the index of the rule in `cond_formats`.
    pub cf_ext_ids: Vec<(String, usize)>,
    /// PivotCharts (by chart id) and their series' cached points, checked against the cells once
    /// every sheet is read.
    pub pivot_charts: Vec<(u32, Vec<crate::chart::PivotSeriesCache>)>,
    /// Shared point-expansion budget across all charts in the workbook.
    pub chart_budget: crate::chart::ChartReadBudget,
    /// Kept extensions of the current sheet's `<extLst>` (URI, rebuilt XML), until attached.
    pub sheet_exts: Vec<(String, String)>,
    /// URIs of the current sheet's extensions that were dropped.
    pub sheet_exts_dropped: Vec<String>,
    /// Cells of the worksheet being read whose formulas lack dynamic-array metadata (legacy
    /// formulas, evaluated with implicit intersection), collected per sheet.
    pub legacy_formulas: Vec<gridcraft_core::CellRef>,
    /// Bytes charged so far for shared formulas expanded into dependent cells (see
    /// [`crate::sheet_read::MAX_SHARED_FORMULA_BYTES`]).
    pub shared_formula_bytes: u64,
    /// Whether GridCraft calculates a function, when the caller says: cell formulas wrapped by
    /// Google Sheets' export are then read as the formula inside (see [`crate::read_xlsx_with`]).
    pub known_function: Option<&'a dyn Fn(&str) -> bool>,
    /// The code of the workbook's Python cells, from its Python part.
    pub python: crate::python_part::ScriptsIn,
    /// The parts `[Content_Types].xml` declares as InkML: read at most once per package, so a
    /// workbook with many drawings does not decompress and parse that part again per drawing.
    pub inkml_parts: Option<Arc<HashSet<String>>>,
    /// Ink creation ids the workbook already holds: a trace that needs a new id mints one no
    /// earlier stroke uses, across every drawing part, not just its own. Reservations for parts
    /// not yet read live in `ink_reserved`, never here, so consuming a reservation can never
    /// take a key an earlier stroke already owns.
    pub ink_keys: HashSet<String>,
    /// Part GUIDs reserved for drawings not yet read: an unkeyed trace mints past these, but a
    /// part still claims its own GUID when its turn comes, even if an earlier part reserved it.
    pub ink_reserved: HashSet<String>,
    /// Keys minted for unkeyed traces rather than taken from a persisted `a16:creationId`. A
    /// persisted key that later collides with one of these takes the key back for its stroke and
    /// the generated owner is rekeyed before the hidden sheet's metadata is applied.
    pub ink_generated_keys: HashSet<String>,
    pub ink_persisted_keys: HashSet<String>,
    pub ink_rekey_conflicts: HashSet<String>,
    /// The current sheet's charts read from chart parts: (model chart id, chart part name). Their
    /// original XML is kept for saving (see `passthrough`).
    pub chart_parts: Vec<(u32, String)>,
    /// Cell elements read so far, across every sheet (capped by `sheet_read::MAX_CELLS`).
    pub cells: u64,
}

/// The most worksheets read from one workbook (as the XLS reader allows). The writer accounts for
/// it too: the veryHidden ink sheet is one more `<sheet>` element on the way out.
pub(crate) const MAX_SHEETS: usize = 4096;
/// The most shared strings read from one workbook (as the XLS reader allows): each is an
/// `Arc<str>` of its own, so a hundred million tiny `<si/>` would ask for gigabytes.
pub(crate) const MAX_STRINGS: usize = 4_000_000;

/// Sheet names taken while reading, compared as `Workbook::sheet_index` compares them (ASCII case
/// folded), with the next `(n)` suffix to try for each base, so renaming duplicates stays linear.
#[derive(Default)]
pub(crate) struct SheetNames {
    taken: HashSet<String>,
    next_suffix: HashMap<String, usize>,
}

impl SheetNames {
    /// Records `name` as taken.
    pub(crate) fn insert(&mut self, name: &str) {
        self.taken.insert(name.to_ascii_lowercase());
    }

    /// A valid name for the `i`-th sheet based on `name`, not yet taken; it is recorded as taken.
    pub(crate) fn unique(&mut self, name: &str, i: usize) -> String {
        let mut base: String = name.chars().filter(|c| !matches!(c, ':' | '\\' | '/' | '?' | '*' | '[' | ']')).take(31).collect();
        if base.trim().is_empty() {
            base = format!("Sheet{}", i + 1);
        }
        if self.taken.insert(base.to_ascii_lowercase()) {
            return base;
        }
        let key: String = base.chars().take(25).collect::<String>().to_ascii_lowercase();
        let mut n = self.next_suffix.get(&key).copied().unwrap_or(2);
        loop {
            // 25 characters of the base, fewer once the suffix grows past ` (999)`, so the name
            // stays within 31 characters however many duplicates there are.
            let suffix = format!(" ({n})");
            let short: String = base.chars().take(31usize.saturating_sub(suffix.len()).min(25)).collect();
            let candidate = format!("{short}{suffix}");
            n = n.saturating_add(1);
            if self.taken.insert(candidate.to_ascii_lowercase()) {
                self.next_suffix.insert(key, n);
                return candidate;
            }
            if n == usize::MAX {
                return base;
            }
        }
    }
}
impl Ctx<'_> {
    /// Reads an optional part from the isolated scan package, bounded overall without touching the
    /// primary package's budget.
    pub(crate) fn read_optional_isolated(&mut self, part: &str, maximum: u64) -> Option<Vec<u8>> {
        if self.optional_scan.is_none() {
            self.optional_scan = Package::open_optional_scan(self.source);
        }
        match self.optional_scan.as_mut()?.read_optional_limited(part, maximum) {
            Ok(Some(bytes)) => Some(bytes),
            _ => None,
        }
    }
    pub fn warn(&mut self, m: impl Into<String>) {
        self.report.warn(m);
    }
    /// Stores the phonetic data read from `xl/sharedStrings.xml`.
    ///
    /// One entry per base text: the writer rebuilds the shared string table from the values the
    /// sheets use and holds each text once (the format's `uniqueCount`), so only one reading can be
    /// written per text. A later `<si>` with a text that is already there is dropped — with a
    /// warning when its data differs, so nothing is lost silently.
    pub fn keep_phonetics(&mut self, list: Vec<PhoneticString>) {
        let mut kept: Vec<PhoneticString> = Vec::new();
        let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let mut conflicts = 0usize;
        for p in list {
            match index.get(p.text.as_str()) {
                Some(&i) => {
                    if kept.get(i).is_some_and(|k| *k != p) {
                        conflicts += 1;
                    }
                }
                None => {
                    index.insert(p.text.clone(), kept.len());
                    kept.push(p);
                }
            }
        }
        if conflicts > 0 {
            self.warn(format!("shared strings: {conflicts} phonetic readings were dropped because another <si> with the same text already had one"));
        }
        self.phonetics = kept;
    }
    /// A fresh id for a chart, picture, shape or table.
    pub fn next_object_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }
    pub fn style(&self, xf: Option<u32>) -> StyleId {
        xf.and_then(|i| self.xf_map.get(i as usize).copied()).unwrap_or_default()
    }
    /// Reads and parses an optional part: problems other than size limits become warnings.
    pub fn optional_xml(&mut self, part: &str) -> Result<Option<El>, IoError> {
        match self.pkg.read_xml(part) {
            Ok(Some(e)) => Ok(Some(e)),
            Ok(None) => {
                self.warn(format!("missing part {part}"));
                Ok(None)
            }
            Err(IoError::TooLarge(m)) => Err(IoError::TooLarge(m)),
            Err(e) => {
                self.warn(format!("skipped {part}: {e}"));
                Ok(None)
            }
        }
    }
}

pub fn find_rel<'r>(rels: &'r [Rel], kind: &str) -> Option<&'r Rel> {
    rels.iter().find(|r| r.kind == kind)
}

/// What one shared string (`si`) may hold: one `phoneticPr`, and its text without a count, as plain
/// text `t`, rich-text runs `r` and phonetic runs `rPh`. The schema allows one `t`, but a second one
/// is text the reader has always kept (joined to the first, as in an inline string), and dropping
/// text would lose the user's data at the next save, so a string past Excel's length is kept whole
/// and warned about instead (its size stays bounded by the part's size limit,
/// [`MAX_PART`](crate::package::MAX_PART) bytes). Of other names, the parser hands over up to
/// [`MAX_UNLISTED_CHILD_NAMES`](xml::MAX_UNLISTED_CHILD_NAMES) once each, which the reader leaves
/// out and counts in a warning, and drops the rest.
const STRING_CHILDREN: &[(&str, usize)] = &[("t", usize::MAX), ("phoneticPr", 1), ("r", usize::MAX), ("rPh", usize::MAX)];

fn read_shared_strings(cx: &mut Ctx<'_>, wb_rels: &[Rel]) -> Result<(), IoError> {
    // Shared strings, streamed item by item. Phonetic (furigana) runs are kept next to the text
    // they annotate, so an open + save does not delete them.
    if let Some(r) = find_rel(wb_rels, "sharedStrings").cloned() {
        match cx.pkg.read(&r.target)? {
            Some(b) => {
                let mut sst = Vec::new();
                let mut phonetics = Vec::new();
                let mut dropped = 0usize;
                let mut long_strings = std::collections::HashSet::new();
                let mut cut = 0usize;
                let mut lost = 0usize;
                let mut unplaced = 0usize;
                let mut props_lost = 0usize;
                let res = xml::parse_streaming(&b, xml::Streaming { split: &["si"], children: STRING_CHILDREN }, &mut |si| {
                    if sst.len() >= MAX_STRINGS {
                        return Err(IoError::TooLarge(format!("the workbook has more than {MAX_STRINGS} shared strings")));
                    }
                    let text = xml::rich_text(&si);
                    // A string that lost a `t` or a run at the element cap lost text.
                    let text_lost = si.cut != 0 && (si.lost(STRING_CHILDREN, "t") || si.lost(STRING_CHILDREN, "r"));
                    let raw = si.kids("rPh").count();
                    if text_lost {
                        // Phonetic runs point into the text as the file held it; a part lost at the
                        // cap moves what came after it, so a run could land on other characters.
                        // All of them, damaged or not, are dropped and counted with the cut, and the
                        // string's phonetic properties go with them, so nothing is filed under the
                        // shortened text, where it would stand in for an intact string's reading.
                        unplaced += raw;
                        props_lost += usize::from(si.child("phoneticPr").is_some());
                    }
                    if si.cut != 0 {
                        cut += 1;
                        // One that lost text and kept none (an empty run kept before it holds
                        // none) counts as missing, as in a table cut short before it, and keeps
                        // its place so the strings after it keep their indexes. One that lost
                        // only phonetic parts keeps its text, empty or not.
                        if text_lost && text.is_empty() {
                            lost += 1;
                            sst.push(None);
                            return Ok(());
                        }
                    }
                    // Cut or not, text longer than Excel allows is counted by each sheet for the
                    // cells that use it.
                    if xml::exceeds_cell_text(&text) {
                        long_strings.insert(sst.len());
                    }
                    if !text_lost {
                        let (runs, props) = xml::phonetic_data(&si, &text);
                        dropped += raw.saturating_sub(runs.len());
                        if !runs.is_empty() || props.is_some() {
                            phonetics.push(PhoneticString { text: text.clone(), runs, props });
                        }
                    }
                    sst.push(Some(Arc::from(text)));
                    Ok(())
                });
                let (dropped_elements, ignored) = match res {
                    Ok(s) => (s.dropped, s.unlisted),
                    Err(xml::StreamFailure { error: IoError::TooLarge(m), .. }) => return Err(IoError::TooLarge(m)),
                    Err(f) => {
                        cx.warn(format!("shared strings are damaged ({}); kept {} strings", f.error, sst.len()));
                        (f.dropped, f.unlisted)
                    }
                };
                if dropped_elements > 0 {
                    cx.warn(format!(
                        "shared strings: dropped {dropped_elements} element(s), counting what they held, that a string may not hold (a second phoneticPr, unknown elements, or more elements than a part may hold)"
                    ));
                }
                if dropped > 0 {
                    cx.warn(format!("shared strings: {dropped} phonetic runs were dropped (bad sb/eb or no reading)"));
                }
                if ignored > 0 {
                    cx.warn(format!(
                        "shared strings: {ignored} element(s) GridCraft does not read (unknown elements) were left out and will not be saved"
                    ));
                }
                if cut > 0 {
                    // A string that kept nothing of its text is said to be missing, so its cells are
                    // not taken for cells that kept part of a string.
                    let missing = if lost > 0 { format!("; {lost} of them kept no text and count as missing strings") } else { String::new() };
                    let phonetic = if unplaced > 0 {
                        format!(
                            "; {unplaced} phonetic run(s) in strings that lost text were dropped, since their offsets point into the text as it was"
                        )
                    } else {
                        String::new()
                    };
                    let props = if props_lost > 0 {
                        format!("; {props_lost} of them dropped their phonetic properties with the text they lost")
                    } else {
                        String::new()
                    };
                    cx.warn(format!(
                        "shared strings: {cut} string(s) were being read when the part reached its element limit; each lost, whole, the parts that did not fit within that limit{missing}{phonetic}{props}"
                    ));
                }
                cx.sst = sst;
                cx.long_strings = long_strings;
                cx.keep_phonetics(phonetics);
            }
            None => cx.warn(format!("missing part {}", r.target)),
        }
    }

    Ok(())
}

fn read_workbook_styles(cx: &mut Ctx<'_>, wb: &mut Workbook, wb_rels: &[Rel]) -> Result<(), IoError> {
    // Theme, then styles: a font's link to the theme's body font is read against it.
    if let Some(r) = find_rel(wb_rels, "theme").cloned()
        && let Some(x) = cx.optional_xml(&r.target)?
    {
        wb.theme = crate::theme::read_theme(&x);
    }
    // Cell checkboxes live in the feature property bags, which styles refer to.
    let mut checkboxes = Vec::new();
    if let Some(r) = find_rel(wb_rels, "FeaturePropertyBag").cloned()
        && let Some(x) = cx.optional_xml(&r.target)?
    {
        checkboxes = crate::feature_bags::checkbox_complements(&x);
    }
    if let Some(r) = find_rel(wb_rels, "styles").cloned() {
        if let Some(x) = cx.optional_xml(&r.target)? {
            let StylesIn { xfs, dxfs, palette, named, num_fmts } = read_styles(&x, &checkboxes, &wb.theme.minor_font);
            cx.num_fmts = num_fmts;
            // Cell format 0 is the Normal cell format: everything on it (font, number format,
            // fill, borders, alignment, protection) is what a cell without its own format shows
            // (#1013).
            if let Some(normal) = xfs.first() {
                cx.styles = StyleTable::with_default(normal.clone());
            }
            cx.xf_map = xfs.into_iter().enumerate().map(|(i, s)| if i == 0 { StyleId::DEFAULT } else { cx.styles.intern(s) }).collect();
            cx.dxfs = dxfs;
            cx.palette = palette;
            wb.cell_styles = named;
        }
    } else {
        cx.warn("no styles part");
    }
    Ok(())
}

/// Read the workbook XML selected by the package's root relationships.
fn workbook_xml(pkg: &mut Package<'_>, part: &str) -> Result<El, IoError> {
    let xml = match pkg.read_xml(part)? {
        Some(xml) => xml,
        None => {
            if pkg.has("xl/workbook.xml") && part != "xl/workbook.xml" {
                pkg.read_xml("xl/workbook.xml")?.ok_or_else(|| IoError::Format("no workbook part".into()))?
            } else if pkg.has("content.xml") {
                return Err(IoError::Format("this is an OpenDocument file, not XLSX".into()));
            } else {
                return Err(IoError::Format("no workbook part".into()));
            }
        }
    };
    if xml.name != "workbook" {
        return Err(IoError::Format(format!("unexpected root element <{}> in workbook part", xml.name)));
    }
    Ok(xml)
}

/// Read workbook-level settings before processing the individual sheets.
fn read_workbook_properties(cx: &mut Ctx<'_>, wb: &mut Workbook, xml: &El) {
    if let Some(p) = xml.child("workbookPr") {
        if p.flag("date1904", false) {
            cx.date_system = DateSystem::D1904;
        }
        wb.remove_personal_info = p.flag("filterPrivacy", false);
        wb.show_objects = match p.attr("showObjects") {
            Some("none") => ShowObjects::None,
            Some("placeholders") => ShowObjects::Placeholders,
            _ => ShowObjects::All,
        };
    }
    wb.date_system = cx.date_system;
    if let Some(c) = xml.child("calcPr") {
        wb.calc.mode = match c.attr("calcMode") {
            Some("manual") => CalcMode::Manual,
            Some("autoNoTable") => CalcMode::AutomaticExceptTables,
            _ => CalcMode::Automatic,
        };
        wb.calc.iterative = c.flag("iterate", false);
        if let Some(n) = c.attr_u32("iterateCount") {
            wb.calc.set_max_iterations(n);
        }
        if let Some(d) = c.attr_f64("iterateDelta") {
            wb.calc.set_max_change(d);
        }
        wb.calc.precision_as_displayed = !c.flag("fullPrecision", true);
        wb.calc.r1c1 = c.attr("refMode") == Some("R1C1");
    }
    if let Some(p) = xml.child("workbookProtection") {
        wb.protected_structure = p.flag("lockStructure", false);
        wb.structure_password = if wb.protected_structure { crate::sheet_read::read_password(p, "workbook") } else { None };
    }
    if let Some(f) = xml.child("fileSharing") {
        // The iterated hash has bare attribute names; the legacy one is `reservationPassword`.
        wb.write_reservation = Some(gridcraft_model::WriteReservation {
            user_name: f.attr("userName").unwrap_or("").to_string(),
            read_only_recommended: f.flag("readOnlyRecommended", false),
            password: crate::sheet_read::read_password(f, "").or_else(|| crate::sheet_read::read_password(f, "reservation")),
        });
    }
}

/// The single window modelled by GridCraft: prefer the first visible window,
/// including the format's default visibility, and otherwise retain the first one.
fn selected_workbook_view(workbook: &El) -> Option<&El> {
    let views = workbook.child("bookViews")?;
    views.kids("workbookView").find(|view| view.attr("visibility").unwrap_or("visible") == "visible").or_else(|| views.child("workbookView"))
}

/// Reads GridCraft's veryHidden ink sheet: `None` when `sheet` is an ordinary one, and
/// `Some(None)` for ours with a damaged or newer layout (its data is skipped, with a warning).
fn read_ink_sheet(cx: &mut Ctx<'_>, sheet: &Sheet) -> Option<Option<crate::ink_sheet::ParsedInkSheet>> {
    if !crate::ink_sheet::is_ink_sheet(sheet) {
        return None;
    }
    match crate::ink_sheet::parse(sheet) {
        Some(parsed) => {
            for warning in &parsed.warnings {
                cx.warn(warning.clone());
            }
            Some(Some(parsed))
        }
        None => {
            cx.warn("the GridCraft ink sheet has an unknown layout; its ink data was skipped");
            Some(None)
        }
    }
}

/// Merges one readable ink sheet's data into the first sheet's. Textures are keyed by their
/// content-derived id, so the same image is kept once; a later sheet never evicts an earlier one,
/// and the store's entry and byte caps still bound the result. Stroke extras are merged per key:
/// the earlier sheet's fields win, later sheets fill only what it left unset, so two sheets that
/// describe the same stroke cannot silently change its brush. Combining the sheets' textures past
/// the store's caps is refused: the later sheet is consumed, so skipping a texture would lose it
/// on the next save.
/// A persisted creation id can arrive after an earlier unkeyed stroke has already minted the same
/// deterministic key (the workbook scan skipped its drawing part). The persisted stroke owns its
/// key; rekey the earlier generated owner(s), keeping every stroke distinct before hidden-sheet
/// brush metadata is applied by key.
fn reconcile_generated_key_collisions(wb: &mut Workbook, conflicts: &HashSet<String>, known_keys: &HashSet<String>, reserved: &HashSet<String>) {
    if conflicts.is_empty() {
        return;
    }
    let mut held: HashSet<String> = wb
        .sheets
        .iter()
        .flat_map(|s| s.shapes.iter())
        .filter_map(|s| s.ink.as_ref().and_then(|i| i.key.clone()))
        .chain(known_keys.iter().cloned())
        .chain(reserved.iter().cloned())
        .collect();
    let mut positions: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    for (si, sheet) in wb.sheets.iter().enumerate() {
        for (sh, shape) in sheet.shapes.iter().enumerate() {
            if let Some(key) = shape.ink.as_ref().and_then(|i| i.key.as_deref())
                && conflicts.contains(key)
            {
                positions.entry(key.to_string()).or_default().push((si, sh));
            }
        }
    }
    for (key, at) in positions {
        // The persisted owner is the last shape read with the key; any earlier owner minted it.
        if at.len() < 2 {
            continue;
        }
        for (si, sh) in &at[..at.len() - 1] {
            let fresh = gridcraft_model::ink_creation_id_free(|k| held.contains(k));
            held.insert(fresh.clone());
            if let Some(ink) = Arc::make_mut(&mut wb.sheets[*si]).shapes[*sh].ink.as_mut() {
                ink.key = Some(fresh);
            }
        }
        let _ = key;
    }
}

fn merge_ink_data(into: &mut crate::ink_sheet::InkSheetData, record_bytes: &mut usize, from: crate::ink_sheet::InkSheetData) -> Result<(), IoError> {
    // When two sheets both record a trace under one key, their trace and dependent metadata must
    // agree; otherwise merging field by field would synthesize a stroke neither sheet recorded.
    // Refuse the open so both sources stay on disk, while an earlier metadata sheet and a later
    // trace sheet (or identical copied sheets) still merge.
    for (key, trace) in &from.traces {
        if let Some(existing) = into.traces.get(key)
            && (existing != trace || into.ink.get(key) != from.ink.get(key))
        {
            return Err(IoError::Format(format!("the workbook's ink sheets hold conflicting traces for stroke {key}")));
        }
    }
    for key in from.ink.keys() {
        if into.traces.contains_key(key) && !from.traces.contains_key(key) {
            return Err(IoError::Format(format!("the workbook's ink sheets hold metadata and a trace separately for stroke {key}")));
        }
    }
    let mut bytes: usize = into.textures.iter().map(|t| t.data.len()).sum();
    for texture in from.textures {
        if into.textures.iter().any(|t| t.id == texture.id) {
            continue;
        }
        if into.textures.len() >= gridcraft_model::MAX_INK_TEXTURES {
            return Err(IoError::TooLarge(format!("more than {} ink textures across the workbook's ink sheets", gridcraft_model::MAX_INK_TEXTURES)));
        }
        if !gridcraft_model::ink::fits_store(bytes, texture.data.len()) {
            return Err(IoError::TooLarge(format!(
                "the workbook's ink textures exceed the {} byte store limit",
                gridcraft_model::ink::MAX_INK_TEXTURE_STORE_BYTES
            )));
        }
        bytes = bytes.saturating_add(texture.data.len());
        into.textures.push(texture);
    }
    let mut records = *record_bytes;
    for (key, extras) in from.ink {
        match into.ink.get_mut(&key) {
            None => {
                if into.ink.len() >= crate::ink_sheet::MAX_INK_ENTRIES {
                    return Err(IoError::TooLarge(format!(
                        "more than {} ink metadata records across the workbook's ink sheets",
                        crate::ink_sheet::MAX_INK_ENTRIES
                    )));
                }
                let cost = crate::ink_sheet::extras_record_bytes(&extras);
                if records.saturating_add(cost) > crate::ink_sheet::MAX_INK_SHEET_BYTES {
                    return Err(IoError::TooLarge(format!(
                        "the workbook's ink records exceed the {}-byte budget",
                        crate::ink_sheet::MAX_INK_SHEET_BYTES
                    )));
                }
                records = records.saturating_add(cost);
                into.ink.insert(key, extras);
            }
            Some(existing) => {
                let before = crate::ink_sheet::extras_record_bytes(existing);
                if existing.texture.is_none() {
                    existing.texture = extras.texture;
                }
                if existing.scale.is_none() {
                    existing.scale = extras.scale;
                }
                if existing.tool.is_none() {
                    existing.tool = extras.tool;
                }
                if existing.order.is_none() {
                    existing.order = extras.order;
                }
                if existing.pressure.is_none() {
                    existing.pressure = extras.pressure;
                }
                let after = crate::ink_sheet::extras_record_bytes(existing);
                records = records.saturating_add(after.saturating_sub(before));
                if records > crate::ink_sheet::MAX_INK_SHEET_BYTES {
                    return Err(IoError::TooLarge(format!(
                        "the workbook's ink records exceed the {}-byte budget",
                        crate::ink_sheet::MAX_INK_SHEET_BYTES
                    )));
                }
            }
        }
    }
    for (key, trace) in from.traces {
        if into.traces.contains_key(&key) {
            continue;
        }
        if into.traces.len() >= crate::ink_sheet::MAX_INK_ENTRIES {
            return Err(IoError::TooLarge(format!(
                "more than {} ink trace records across the workbook's ink sheets",
                crate::ink_sheet::MAX_INK_ENTRIES
            )));
        }
        let cost = crate::ink_sheet::trace_record_bytes(&trace);
        if records.saturating_add(cost) > crate::ink_sheet::MAX_INK_SHEET_BYTES {
            return Err(IoError::TooLarge(format!("the workbook's ink records exceed the {}-byte budget", crate::ink_sheet::MAX_INK_SHEET_BYTES)));
        }
        records = records.saturating_add(cost);
        into.traces.insert(key, trace);
    }
    *record_bytes = records;
    Ok(())
}

/// Reads the threaded-comment person names, when the workbook has that part: id → display name.
fn read_persons(cx: &mut Ctx<'_>, wb_rels: &[Rel]) {
    if let Some(r) = find_rel(wb_rels, "person").cloned()
        && let Ok(Some(x)) = cx.pkg.read_xml(&r.target)
    {
        for p in x.kids("person") {
            if let (Some(id), Some(n)) = (p.attr("id"), p.attr("displayName")) {
                cx.persons.insert(id.to_string(), n.to_string());
            }
        }
    }
}

/// The visibility a `<sheet>` declares; absent is visible.
fn sheet_visibility(se: &El) -> Visibility {
    match se.attr("state") {
        Some("hidden") => Visibility::Hidden,
        Some("veryHidden") => Visibility::VeryHidden,
        _ => Visibility::Visible,
    }
}

/// Consumes `sheet`'s data into `ink_data` when it is a readable GridCraft ink sheet. Returns
/// whether the sheet was consumed: a workbook holds no visible copy of it then, and a sheet this
/// version cannot read stays an ordinary sheet (so a save never deletes it). A later readable
/// sheet whose textures would exceed the workbook's store limits refuses the open instead of
/// being consumed with those textures dropped.
fn consume_ink_sheet(cx: &mut Ctx<'_>, sheet: &Sheet, ink_data: &mut Option<(crate::ink_sheet::InkSheetData, usize)>) -> Result<bool, IoError> {
    let Some(Some(parsed)) = read_ink_sheet(cx, sheet) else { return Ok(false) };
    if !parsed.complete {
        return Ok(false);
    }
    let data = parsed.data;
    match ink_data {
        Some((merged, records)) => merge_ink_data(merged, records, data)?,
        None => {
            let records = crate::ink_sheet::records_bytes(&data);
            *ink_data = Some((data, records));
        }
    }
    Ok(true)
}

pub fn read_xlsx<'a>(bytes: &'a [u8], opts: crate::ReadOptions<'a>) -> Result<(Workbook, ReadReport), IoError> {
    let functions = opts.functions;
    let known_function = opts.known_function;
    let pkg = Package::open(bytes)?;
    let mut cx = Ctx {
        pkg,
        source: bytes,
        optional_scan: None,
        report: ReadReport::default(),
        sst: vec![],
        long_strings: Default::default(),
        phonetics: vec![],
        xf_map: vec![],
        dxfs: vec![],
        palette: crate::tables::INDEXED.to_vec(),
        date_system: DateSystem::D1900,
        styles: StyleTable::default(),
        persons: Default::default(),
        next_id: 1,
        num_fmts: Default::default(),
        cell_pictures: vec![],
        cf_ext_ids: vec![],
        pivot_charts: vec![],
        chart_budget: crate::chart::ChartReadBudget::new(),
        sheet_exts: vec![],
        sheet_exts_dropped: vec![],
        legacy_formulas: vec![],
        shared_formula_bytes: 0,
        known_function,
        python: Default::default(),
        inkml_parts: None,
        ink_keys: HashSet::new(),
        ink_reserved: HashSet::new(),
        ink_generated_keys: HashSet::new(),
        ink_persisted_keys: HashSet::new(),
        ink_rekey_conflicts: HashSet::new(),
        chart_parts: vec![],
        cells: 0,
    };
    let root_rels = cx.pkg.rels("")?;
    let wb_part = find_rel(&root_rels, "officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "xl/workbook.xml".into());
    let wb_xml = workbook_xml(&mut cx.pkg, &wb_part)?;
    let wb_rels = cx.pkg.rels(&wb_part)?;
    crate::drawing::reserve_workbook_ink_guids(&mut cx, &wb_rels)?;
    let mut kept = crate::passthrough::KeptReader::new(&mut cx);
    cx.cell_pictures = match crate::richdata::read(&mut cx, &wb_rels) {
        Ok(pictures) => pictures,
        Err(error) => {
            cx.warn(format!("cell-picture data could not be read ({error}); scalar fallbacks were retained"));
            vec![]
        }
    };
    // The code of Python cells, which their formulas name by index.
    cx.python = crate::python_part::read(&mut cx, &wb_rels)?;
    let mut wb = Workbook::new();
    wb.sheets.clear();

    read_workbook_styles(&mut cx, &mut wb, &wb_rels)?;
    read_shared_strings(&mut cx, &wb_rels)?;

    read_persons(&mut cx, &wb_rels);

    read_workbook_properties(&mut cx, &mut wb, &wb_xml);
    let view_el = selected_workbook_view(&wb_xml);
    let active_tab = view_el.and_then(|v| v.attr_u32("activeTab")).unwrap_or(0) as usize;
    if let Some(v) = view_el {
        // The window's display settings (Excel's "Display options for this workbook").
        // Absent attributes take the format's defaults, which is also what a workbook
        // without a <workbookView> gets.
        wb.view = WorkbookView {
            show_sheet_tabs: v.flag("showSheetTabs", true),
            show_horizontal_scroll: v.flag("showHorizontalScroll", true),
            show_vertical_scroll: v.flag("showVerticalScroll", true),
            tab_ratio: v.attr_u32("tabRatio").unwrap_or(600).min(WorkbookView::MAX_TAB_RATIO),
        };
    }

    // Sheets. `file_to_model[i]` maps the i-th <sheet> to a model sheet index.
    let mut file_to_model: Vec<Option<usize>> = vec![];
    // Legacy formula cells per model sheet, rewritten once names and tables are known.
    let mut legacy_formulas: Vec<(usize, Vec<gridcraft_core::CellRef>)> = vec![];
    let mut pivot_caches = crate::pivot::CachesIn::new(&wb_xml, &wb_rels);
    pivot_caches.read_connections(&mut cx, &wb_rels);
    let sheet_els: Vec<&El> = wb_xml.child("sheets").map(|s| s.kids("sheet").collect()).unwrap_or_default();
    if sheet_els.len() > MAX_SHEETS {
        return Err(IoError::TooLarge(format!("the workbook has more than {MAX_SHEETS} sheets")));
    }
    let mut rel_by_id: HashMap<&str, &Rel> = HashMap::with_capacity(wb_rels.len());
    for r in &wb_rels {
        // The first of duplicate ids wins, as a linear search would find it.
        rel_by_id.entry(r.id.as_str()).or_insert(r);
    }
    let mut names = SheetNames::default();
    let mut ink_data: Option<(crate::ink_sheet::InkSheetData, usize)> = None;
    for (i, se) in sheet_els.iter().enumerate() {
        let name = se.attr("name").unwrap_or("").to_string();
        let rel = se.attr("id").and_then(|id| rel_by_id.get(id).copied()).cloned();
        let Some(rel) = rel else {
            cx.warn(format!("sheet \"{name}\" has no part; skipped"));
            file_to_model.push(None);
            continue;
        };
        if rel.kind == "chartsheet" {
            // Kept as it is and written back in place (see `passthrough`); nothing to model.
            file_to_model.push(None);
            continue;
        }
        if rel.kind != "worksheet" {
            cx.warn(format!("sheet \"{name}\" is a {} and was skipped", rel.kind));
            file_to_model.push(None);
            continue;
        }
        let name = names.unique(&name, i);
        cx.legacy_formulas.clear();
        let (mut sheet, read_controls) = match crate::sheet_read::read_sheet(&mut cx, &rel.target, &name) {
            Ok(s) => s,
            Err(IoError::TooLarge(m)) => return Err(IoError::TooLarge(m)),
            Err(e) => {
                cx.warn(format!("sheet \"{name}\" could not be read: {e}"));
                cx.legacy_formulas.clear();
                (Sheet::new(name.clone()), Default::default())
            }
        };
        let mut external_pivots = vec![];
        sheet.visibility = sheet_visibility(se);
        // GridCraft's own veryHidden ink sheet: read for the textures and per-stroke data Excel
        // can't hold, then dropped from the model (it is written again on save only while that
        // data exists), so it never shows as a sheet and never reaches the passthrough. One this
        // version cannot read (a damaged layout, or one a newer GridCraft wrote) stays an ordinary
        // model sheet, so saving here never deletes data a later version still understands.
        if consume_ink_sheet(&mut cx, &sheet, &mut ink_data)? {
            // The sheet never reaches `wb.sheets`, so it must not claim an index: the next
            // retained worksheet would be handed these positions and have its own dynamic
            // references rewritten as legacy ones.
            cx.legacy_formulas.clear();
            file_to_model.push(None);
            continue;
        }
        legacy_formulas.push((wb.sheets.len(), std::mem::take(&mut cx.legacy_formulas)));
        match crate::pivot::read_pivots(&mut cx, &mut pivot_caches, &rel.target, &name) {
            Ok(p) => {
                sheet.pivots = p.tables;
                external_pivots = p.external;
            }
            Err(IoError::TooLarge(m)) => return Err(IoError::TooLarge(m)),
            Err(e) => cx.warn(format!("PivotTables on sheet \"{name}\" could not be read: {e}")),
        }
        sheet.preserved = kept.sheet(&mut cx, &rel.target, &name, &external_pivots, &read_controls);
        sheet.preserved = crate::extlist::keep_sheet(&mut cx, &name, sheet.preserved.take(), kept.keeps());
        sheet.file_id = se.attr_u32("sheetId").unwrap_or(0);
        kept.charts(&mut cx, &mut sheet);
        file_to_model.push(Some(wb.sheets.len()));
        wb.sheets.push(Arc::new(sheet));
    }
    if wb.sheets.is_empty() {
        cx.warn("the workbook has no worksheets; added an empty sheet");
        wb.sheets.push(Arc::new(Sheet::new("Sheet1")));
    }
    wb.set_active_sheet(file_to_model.get(active_tab).copied().flatten().unwrap_or(0));
    reconcile_generated_key_collisions(&mut wb, &cx.ink_rekey_conflicts, &cx.ink_keys, &cx.ink_reserved);
    if let Some((data, _)) = ink_data {
        for warning in crate::ink_sheet::apply_to_workbook(&mut wb, data)?.warnings {
            cx.warn(warning);
        }
    }
    // PivotChart series whose references don't hold their cached points plot the cache.
    crate::chart::plot_pivot_caches(&mut wb, &cx.pivot_charts);

    // Defined names. Chartex parts refer to their data through hidden `_xlchart.*` names.
    let mut chart_names: Vec<(String, String)> = vec![];
    if let Some(dn) = wb_xml.child("definedNames") {
        for d in dn.kids("definedName") {
            let Some(name) = d.attr("name") else { continue };
            let scope = match d.attr_u32("localSheetId") {
                Some(i) => match file_to_model.get(i as usize).copied().flatten() {
                    Some(m) => Some(m),
                    None => continue,
                },
                None => None,
            };
            let text = d.text.trim();
            let lname = name.to_ascii_lowercase();
            if lname == "_xlnm._filterdatabase" {
                continue;
            }
            if lname.starts_with("_xlchart.") {
                chart_names.push((lname, crate::fmla::from_file(&crate::chart::chart_ref_from_file(text))));
                continue;
            }
            if lname == "_xlnm.print_area" || lname == "_xlnm.print_titles" {
                if let Some(si) = scope
                    && let Some(sheet) = wb.sheet_mut(si)
                {
                    if lname == "_xlnm.print_area" {
                        sheet.print.print_area = parse_print_area(text);
                    } else {
                        let (rows, cols) = parse_print_titles(text);
                        sheet.print.title_rows = rows;
                        sheet.print.title_cols = cols;
                    }
                }
                continue;
            }
            wb.names.push(DefinedName {
                name: name.to_string(),
                scope,
                formula: crate::fmla::from_file(text),
                comment: d.attr("comment").unwrap_or("").to_string(),
                hidden: d.flag("hidden", false),
            });
        }
    }

    if !chart_names.is_empty() {
        let resolve = |f: &mut String| {
            if let Some((_, r)) = chart_names.iter().find(|(n, _)| f.eq_ignore_ascii_case(n)) {
                *f = r.clone();
            }
        };
        for sheet in wb.sheets.iter_mut().filter(|s| !s.charts.is_empty()) {
            for ch in Arc::make_mut(sheet).charts.iter_mut() {
                for s in ch.series.iter_mut() {
                    resolve(&mut s.values);
                    s.categories.iter_mut().for_each(&resolve);
                    s.name.iter_mut().for_each(&resolve);
                }
            }
        }
    }

    // Document properties.
    if let Some(r) = find_rel(&root_rels, "core-properties").cloned()
        && let Ok(Some(x)) = cx.pkg.read_xml(&r.target)
    {
        let get = |n: &str| x.child(n).map(|e| e.text.clone()).unwrap_or_default();
        wb.props.title = get("title");
        wb.props.subject = get("subject");
        wb.props.author = get("creator");
        wb.props.keywords = get("keywords");
        wb.props.description = get("description");
    }
    if let Some(r) = find_rel(&root_rels, "extended-properties").cloned()
        && let Ok(Some(x)) = cx.pkg.read_xml(&r.target)
    {
        wb.props.company = x.child("Company").map(|e| e.text.clone()).unwrap_or_default();
    }

    // A VBA project is carried through unchanged: GridCraft never runs macros, but preserving the
    // binary keeps macro-enabled workbooks from being silently stripped on save.
    if let Some(r) = find_rel(&wb_rels, "vbaProject").cloned() {
        match cx.pkg.read(&r.target) {
            Ok(Some(data)) => {
                wb.vba_project = Some(data.into());
                cx.warn("macros (VBA project) were kept but not executed");
            }
            Ok(None) => cx.warn("macros (VBA project) reference a missing part and were dropped"),
            Err(IoError::TooLarge(m)) => return Err(IoError::TooLarge(m)),
            Err(e) => cx.warn(format!("macros (VBA project) could not be read and were dropped: {e}")),
        }
    }
    wb.preserved = kept.workbook(&mut cx, &wb_part, &wb_xml, &file_to_model);
    if let Some(w) = cx.python.warning() {
        cx.warn(w);
    }
    // Calls of LAMBDA names are spelled like the names (the parser upper-cases them).
    wb.apply_name_call_case();
    // Legacy formulas read as dynamic-array formulas with Excel's implicit `@`.
    crate::array_formula::apply_legacy(&mut wb, legacy_formulas, functions);
    wb.styles = cx.styles;
    wb.phonetics = cx.phonetics;
    Ok((wb, cx.report))
}

/// Strips a sheet qualifier (`'My Sheet'!$A$1` → `$A$1`).
fn strip_sheet(s: &str) -> &str {
    match s.rfind('!') {
        Some(i) => s.get(i + 1..).unwrap_or(""),
        None => s,
    }
}

pub fn parse_print_area(text: &str) -> Option<RangeRef> {
    let first = text.split(',').next()?;
    let r = strip_sheet(first.trim()).replace('$', "");
    RangeRef::parse(&r)
}

/// A print-titles span: the first and last row (or column) repeated on each page.
type TitleSpan = Option<(u32, u32)>;

pub fn parse_print_titles(text: &str) -> (TitleSpan, TitleSpan) {
    let mut rows = None;
    let mut cols = None;
    for part in text.split(',') {
        let p = strip_sheet(part.trim()).replace('$', "");
        let Some((a, b)) = p.split_once(':') else { continue };
        if let (Ok(r0), Ok(r1)) = (a.parse::<u32>(), b.parse::<u32>()) {
            if r0 >= 1 && r1 >= r0 && r1 <= gridcraft_core::MAX_ROWS {
                rows = Some((r0 - 1, r1 - 1));
            }
        } else if let (Some(c0), Some(c1)) = (gridcraft_core::letters_to_col(a), gridcraft_core::letters_to_col(b))
            && c1 >= c0
        {
            cols = Some((c0, c1));
        }
    }
    (rows, cols)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gridcraft_model::{Anchor, Color, InkStyle, InkTexture};

    use super::*;

    /// Two sheets with different traces under one key are refused instead of merging the later
    /// extras onto the earlier trace and synthesizing a stroke neither sheet recorded.
    #[test]
    fn merging_conflicting_traces_is_refused() {
        let key = "{11111111-2222-3333-4444-555555555555}";
        let trace = |text: &str| crate::ink_sheet::InkTrace {
            anchor: Anchor::default(),
            fill: Color::Auto,
            line: Color::rgb(0x1F, 0x5F, 0xC9),
            rotation: 0.0,
            text: text.into(),
            style: InkStyle { key: Some(key.into()), ..Default::default() },
            fallback_pads: None,
        };
        let mut into = crate::ink_sheet::InkSheetData { traces: [(key.to_string(), trace("0,0;1,0"))].into(), ..Default::default() };
        let from = crate::ink_sheet::InkSheetData {
            ink: [(key.to_string(), crate::ink_sheet::InkExtras { texture: Some("ab".repeat(16)), ..Default::default() })].into(),
            traces: [(key.to_string(), trace("0,0;2,0"))].into(),
            ..Default::default()
        };
        let mut records = crate::ink_sheet::records_bytes(&into);
        let err = merge_ink_data(&mut into, &mut records, from).expect_err("the conflicting trace is refused");
        assert!(matches!(err, IoError::Format(_)), "{err}");
        assert!(into.ink.is_empty(), "the later extras are not applied to the earlier trace");
        assert_eq!(into.traces[key].text, "0,0;1,0");
    }

    /// Merging textures past the store's byte budget is refused rather than dropping the later
    /// sheet's textures on save.
    #[test]
    fn merging_textures_past_the_store_budget_is_refused() {
        let big = |seed: u8| InkTexture {
            id: format!("{seed:032x}"),
            name: "t.png".into(),
            mime: "image/png".into(),
            data: Arc::new(vec![seed; gridcraft_model::ink::MAX_INK_TEXTURE_BYTES]),
            width: 1,
            height: 1,
        };
        let mut into = crate::ink_sheet::InkSheetData { textures: (0..4u8).map(big).collect(), ..Default::default() };
        let from = crate::ink_sheet::InkSheetData {
            textures: vec![InkTexture {
                id: "f".repeat(32),
                name: "extra.png".into(),
                mime: "image/png".into(),
                data: Arc::new(vec![0]),
                width: 1,
                height: 1,
            }],
            ..Default::default()
        };
        let mut records = crate::ink_sheet::records_bytes(&into);
        let err = merge_ink_data(&mut into, &mut records, from).expect_err("the fifth texture is past the store byte budget");
        assert!(matches!(err, IoError::TooLarge(_)), "{err}");
        assert!(err.to_string().contains(&gridcraft_model::ink::MAX_INK_TEXTURE_STORE_BYTES.to_string()), "{err}");
    }
}
