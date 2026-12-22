//! The `GridCraft Ink` veryHidden worksheet: the extension channel for ink data Excel cannot
//! hold.
//!
//! Excel keeps a veryHidden worksheet and its cell values across open and save (verified against
//! Excel 365), while it drops unknown `inkml:brushProperty` names, unreferenced `customXml` parts
//! and unknown `a:ext` children. So the parts of a GridCraft ink stroke the format has no room
//! for — the imported texture a pen paints with, the scale it repeats at, and a brush subtype
//! Excel cannot tell apart (Fountain Pen and Brush Pen are identical in InkML) — travel here,
//! keyed by the stroke's `a16:creationId` GUID, which Excel does preserve.
//!
//! Every native stroke also keeps its editable trace here, so a workbook with ink always gains
//! the sheet: an older GridCraft build that only reads the PNG fallback writes an ordinary picture
//! back, and the picture's `descr` plus the trace recover the stroke. A workbook with neither ink
//! nor textures gains no sheet.
//!
//! Layout (row-major, so a person opening the sheet sees a small table):
//!
//! ```text
//! A1  GridCraft Ink      B1  1 (format version)
//! A2  kind               B2  key        C2 name  D2 mime  E2 width  F2 height  G2 data
//! A3  texture            B3  <id>       C3 …     D3 …     E3 …      F3 …       G3.. base64 chunks
//! A4  ink                B4  <GUID>     C4 {"texture":"…","scale":0.5,"tool":"brushPen"}
//! D4.. base64 chunks of a partial pressure list (u16 little-endian), when the stroke has one
//! A5  trace              B5  <GUID>     C5.. base64 chunks of the stroke's editable record
//! ```
//!
//! The trace row holds the shape's editable geometry and full brush. Excel keeps the InkML part
//! and ignores the fallback picture's alt text, but an older GridCraft build only reads the
//! fallback picture and writes it back as an ordinary picture; the fallback picture's `descr`
//! names the stroke's key (`gridcraft:ink:<GUID>`), so when a later save replaces the InkML part
//! with that picture the stroke is rebuilt from the trace instead of being lost.
//!
//! Base64 is split under the 32,767-character cell limit. Everything read back is hostile input:
//! sizes, counts and ids are capped and re-checked through [`InkTexture::from_parts`].

use std::borrow::Cow;
use std::collections::BTreeMap;

use gridcraft_core::{CellRef, Value};
use gridcraft_model::ink::{InkTexture, MAX_INK_TEXTURE_BYTES};
use gridcraft_model::{Anchor, Color, Image, InkStyle, InkTool, Shape, ShapeKind, Sheet, Visibility, Workbook};
use serde::{Deserialize, Serialize};

use crate::IoError;

/// The sheet's name, and the marker its A1 holds so a sheet of the same name that is not ours
/// (a person's own sheet) is never mistaken for it.
pub const INK_SHEET_NAME: &str = "GridCraft Ink";
const INK_SHEET_MARKER: &str = "GridCraft Ink";
/// The layout version written in B1; only this one is read.
const INK_SHEET_VERSION: f64 = 1.0;
/// Characters of base64 per cell, under the 32,767 a cell may hold.
const CHUNK_CHARS: usize = 30_000;
/// The most textures and ink entries a sheet may declare: far beyond any real drawing, so a
/// hostile file can't make the reader allocate without bound.
pub(crate) const MAX_INK_ENTRIES: usize = 100_000;
/// The longest stable key (a GUID is 38 characters) and name kept from a file.
const MAX_KEY_CHARS: usize = 64;
/// The most partial pressure samples all ink rows of one sheet may carry, so a hostile sheet
/// cannot allocate without bound. Far past any real drawing. The writer refuses a save past it
/// so every sample the writer commits can be restored by the reader.
pub(crate) const MAX_INK_PRESSURE_TOTAL: usize = 1_048_576;

/// The pressure total limit, with a test hook so a test can exercise the cutoff with small lists.
pub(crate) fn pressure_total_limit() -> usize {
    #[cfg(test)]
    if let Some(limit) = PRESSURE_LIMIT_FOR_TEST.with(std::cell::Cell::get) {
        return limit;
    }
    MAX_INK_PRESSURE_TOTAL
}

#[cfg(test)]
std::thread_local! {
    /// Smaller pressure-sample total for tests.
    pub(crate) static PRESSURE_LIMIT_FOR_TEST: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}
/// The most bytes one `trace` row's JSON may decode to: enough for the model's longest stroke
/// (20,000 points) with its full brush, without letting a hostile sheet allocate without bound.
pub(crate) const MAX_INK_TRACE_BYTES: usize = 4 * 1024 * 1024;
const MAX_INK_TEXTURE_ATTEMPTS: usize = gridcraft_model::ink::MAX_INK_TEXTURE_STORE_BYTES / 3 * 4 + 4 * gridcraft_model::ink::MAX_INK_TEXTURES;
/// The most decoded trace/extras bytes one ink sheet may retain, so many valid rows cannot make
/// the reader keep an unbounded set of records.
pub(crate) const MAX_INK_SHEET_BYTES: usize = 64 * 1024 * 1024;
/// The encoded attempt budget for trace rows: enough for the base64 form (plus per-row padding)
/// of every decoded record the writer accepts, while still bounding rejected-row decode work.
const MAX_INK_TRACE_ATTEMPTS: usize = MAX_INK_SHEET_BYTES / 3 * 4 + 4 * MAX_INK_ENTRIES;
/// The most bytes of stroke text, brush and pressure the fallback-picture recovery may clone
/// across one workbook. Many pictures can name the same trace in their `descr`, so charging each
/// recovered copy against this workbook-wide budget keeps one trace's text from being cloned once
/// per picture without bound. Pictures past the budget stay ordinary pictures, with a warning.
pub(crate) const MAX_INK_RECOVERED_BYTES: usize = 64 * 1024 * 1024;
/// The recovery budget, with a test hook so a test can exercise the cutoff without building tens
/// of megabytes of trace text.
fn recovered_bytes_limit() -> usize {
    #[cfg(test)]
    if let Some(limit) = RECOVERY_BUDGET_FOR_TEST.with(std::cell::Cell::get) {
        return limit;
    }
    MAX_INK_RECOVERED_BYTES
}

/// The deferred-record budget, with its own test hook.
fn deferred_bytes_limit() -> usize {
    #[cfg(test)]
    if let Some(limit) = DEFERRED_BUDGET_FOR_TEST.with(std::cell::Cell::get) {
        return limit;
    }
    gridcraft_model::ink::MAX_INK_DEFERRED_BYTES
}

#[cfg(test)]
std::thread_local! {
    /// Smaller fallback-picture recovery budget for tests.
    pub(crate) static RECOVERY_BUDGET_FOR_TEST: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// Smaller deferred-record budget for tests.
    pub(crate) static DEFERRED_BUDGET_FOR_TEST: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}
/// The prefix the fallback picture's `descr` (alt text) carries to name the stroke it falls back
/// for. An older GridCraft that rewrites the picture keeps its `descr`, so reopening that save
/// here can look up the stroke's trace in this sheet. The equation marker uses the same style.
pub const INK_FALLBACK_PREFIX: &str = "gridcraft:ink:";

/// The `descr` text of the fallback picture of the stroke keyed `key`.
pub fn fallback_descr(key: &str) -> String {
    format!("{INK_FALLBACK_PREFIX}{key}")
}

/// The stroke key a fallback picture's `descr` names, when it carries the marker.
pub fn fallback_key(descr: &str) -> Option<String> {
    gridcraft_model::ink_guid(descr.trim().strip_prefix(INK_FALLBACK_PREFIX)?)
}

/// Pads a fallback picture added around the trace bounds, when its stored box is exactly the
/// trace bounds plus the brush radius on the right/bottom and cropped left/top. An unpadded or
/// arbitrarily resized legacy picture does not match and keeps the old origin behaviour.
fn padded_picture_pads(trace: &InkTrace, image: &Anchor, sheet: &Sheet) -> Option<[f32; 4]> {
    if let Some(pads) = trace.fallback_pads {
        return Some(pads);
    }
    let px_per_cm = 96.0f64 / 2.54;
    let diameter = match trace.style.tool {
        InkTool::Highlighter => trace.style.height_cm,
        _ => trace.style.width_cm,
    };
    let radius = f64::from(diameter) * px_per_cm / 2.0;
    if !radius.is_finite() || radius <= 0.0 {
        return None;
    }
    let (aw, ah) = (f64::from(trace.anchor.width), f64::from(trace.anchor.height));
    // An untouched legacy fallback is exactly the anchor's box; a padded picture differs even
    // when an older save resized it, so the trace-derived pads stay independent of its dimensions.
    if (f64::from(image.width) - aw).abs() <= 0.01 && (f64::from(image.height) - ah).abs() <= 0.01 {
        return None;
    }
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (0.0f64, aw, 0.0f64, ah);
    for part in trace.text.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (x, y) = part.split_once(',')?;
        let (Ok(x), Ok(y)) = (x.trim().parse::<f64>(), y.trim().parse::<f64>()) else { return None };
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        // Match the writer's f64 1/1000 cm quantization before measuring the extents.
        let units_per_px = 1000.0 / px_per_cm;
        let x = (x * units_per_px).round() / units_per_px;
        let y = (y * units_per_px).round() / units_per_px;
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let left_extra = radius + (-min_x).max(0.0);
    let top_extra = radius + (-min_y).max(0.0);
    let right_extra = radius + (max_x - aw).max(0.0);
    let bottom_extra = radius + (max_y - ah).max(0.0);
    let origin_x = (sheet.col_left(trace.anchor.cell.col) + f64::from(trace.anchor.dx)).max(0.0);
    let origin_y = (sheet.row_top(trace.anchor.cell.row) + f64::from(trace.anchor.dy)).max(0.0);
    let pads = [left_extra.min(origin_x), top_extra.min(origin_y), right_extra, bottom_extra];
    Some(pads.map(|p| p as f32))
}

/// The GridCraft-only data of one ink stroke, as the hidden sheet holds it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InkExtras {
    /// Id of the imported texture the stroke paints with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<String>,
    /// How many stroke widths one repeat of the texture spans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
    /// The GridCraft brush subtype (`fountainPen`, `brushPen`, …): Excel cannot tell the last two
    /// apart, and it drops the private `brushProperty` that would.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Draw order for Ink Replay. Excel drops the private `gridcraftOrder` brush property, so this
    /// is the only channel that survives an Excel round trip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
    /// The recorded pressure samples when there are fewer than the stroke has points: InkML's
    /// `F` channel is one value per point, so a partial device recording has no place there and
    /// travels in this sheet's chunked cells instead.
    #[serde(skip)]
    pub pressure: Option<Vec<u16>>,
}

impl InkExtras {
    /// Whether the record holds anything at all.
    pub fn is_empty(&self) -> bool {
        self.texture.is_none()
            && self.scale.is_none()
            && self.tool.is_none()
            && self.order.is_none()
            && self.pressure.as_ref().is_none_or(Vec::is_empty)
    }
}

/// The editable trace of one native ink stroke, kept so an older GridCraft save that replaces the
/// InkML part with the PNG fallback picture can be recovered here without losing the stroke.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InkTrace {
    pub anchor: Anchor,
    #[serde(default)]
    pub fill: Color,
    pub line: Color,
    #[serde(default)]
    pub rotation: f32,
    pub text: String,
    pub style: InkStyle,
    /// The exact fallback-picture padding the writer applied when this trace was saved, so
    /// recovery does not have to infer it from resized pictures or later sheet geometry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_pads: Option<[f32; 4]>,
}

/// Everything the hidden sheet carries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InkSheetData {
    pub textures: Vec<InkTexture>,
    /// Stable stroke key (`a16:creationId`) → the stroke's GridCraft-only data.
    pub ink: BTreeMap<String, InkExtras>,
    /// Stable stroke key → the stroke's editable trace, kept for an older GridCraft round trip.
    pub traces: BTreeMap<String, InkTrace>,
}

/// The records of fallback pictures that could not be recovered within the clone budget. Stored
/// in [`Workbook::ink_pending`] as JSON and merged back into the one hidden ink sheet on save.
#[derive(Default, Serialize, Deserialize)]
struct DeferredInk {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    ink: BTreeMap<String, InkExtras>,
    /// The extras' partial pressure lists, which [`InkExtras`] serializes with `skip`: they travel
    /// in the hidden sheet's chunked cells, so deferred JSON keeps them beside the extras.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pressure: BTreeMap<String, Vec<u16>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    traces: BTreeMap<String, InkTrace>,
    /// The picture each deferred key belonged to, so a deleted owner's record cannot later attach
    /// to a new picture that reuses the same description.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    owners: BTreeMap<String, Vec<PendingOwner>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct PendingOwner {
    sheet: String,
    #[serde(default)]
    uid: u64,
    #[serde(default)]
    file_id: u32,
    id: u32,
    alt: String,
    mime: String,
    #[serde(default)]
    data_len: usize,
    #[serde(default)]
    fingerprint: u64,
}

/// Registers every fallback picture on a copied sheet as an owner of the existing deferred
/// record for its stroke key, so deleting the original sheet does not drop the copy's data.
pub fn register_copied_pending_owners(wb: &mut Workbook, copy: &Sheet, source_name: &str) -> Result<(), IoError> {
    let Some(pending) = wb.ink_pending.as_deref() else { return Ok(()) };
    let Ok(mut deferred) = serde_json::from_str::<DeferredInk>(pending) else { return Ok(()) };
    // Retire owners whose picture no longer exists in the live workbook (for example a copy that
    // was deleted after being registered), reclaiming capacity before charging new owners.
    let current: Vec<(&Sheet, std::collections::HashMap<u32, Vec<&Image>>)> = wb
        .sheets
        .iter()
        .map(|sheet| {
            let mut images: std::collections::HashMap<u32, Vec<&Image>> = std::collections::HashMap::new();
            for img in &sheet.images {
                images.entry(img.id).or_default().push(img);
            }
            (sheet.as_ref(), images)
        })
        .collect();
    let mut changed = false;
    let mut retired = Vec::new();
    for (key, owners) in deferred.owners.iter_mut() {
        let before = owners.len();
        owners.retain(|owner| {
            current.iter().any(|(sheet, images)| {
                owner_sheet_matches(owner, sheet) && images.get(&owner.id).is_some_and(|imgs| imgs.iter().any(|img| owner_image_matches(owner, img)))
            })
        });
        if owners.len() != before {
            changed = true;
        }
        if owners.is_empty() {
            retired.push(key.clone());
        }
    }
    for key in retired {
        deferred.owners.remove(&key);
        deferred.traces.remove(&key);
        deferred.ink.remove(&key);
        deferred.pressure.remove(&key);
    }
    let Some(source) = wb.sheets.iter().find(|sheet| sheet.name == source_name) else { return Ok(()) };
    for (index, image) in copy.images.iter().enumerate() {
        let Some(key) = fallback_key(&image.alt) else { continue };
        let Some(owners) = deferred.owners.get_mut(&key) else { continue };
        if owners.iter().any(|owner| owner.uid == copy.uid.get() && owner.id == image.id) {
            continue;
        }
        let fingerprint = image_fingerprint(image);
        let Some(source_image) = source.images.get(index) else { continue };
        if source_image.alt != image.alt
            || source_image.mime != image.mime
            || source_image.data.len() != image.data.len()
            || image_fingerprint(source_image) != fingerprint
        {
            continue;
        }
        if !owners.iter().any(|owner| owner_sheet_matches(owner, source) && owner_image_matches(owner, source_image)) {
            continue;
        }
        owners.push(PendingOwner {
            sheet: copy.name.clone(),
            uid: copy.uid.get(),
            file_id: copy.file_id,
            id: image.id,
            alt: image.alt.clone(),
            mime: image.mime.clone(),
            data_len: image.data.len(),
            fingerprint,
        });
        changed = true;
    }
    if changed {
        let Ok(json) = serde_json::to_string(&deferred) else { return Ok(()) };
        if json.len() > gridcraft_model::ink::MAX_INK_DEFERRED_BYTES {
            return Err(IoError::TooLarge(format!(
                "the GridCraft ink deferred records would exceed the {} byte pending budget",
                gridcraft_model::ink::MAX_INK_DEFERRED_BYTES
            )));
        }
        wb.ink_pending = Some(std::sync::Arc::from(json));
    }
    Ok(())
}

/// Updates deferred owner descriptors when an existing sheet is renamed, so a rename followed
/// by a native JSON reload still finds the owner by its updated name.
pub fn rename_pending_owner_sheet(wb: &mut Workbook, old: &str, new: &str) -> Result<(), IoError> {
    if old == new {
        return Ok(());
    }
    let Some(pending) = wb.ink_pending.as_deref() else { return Ok(()) };
    let Ok(mut deferred) = serde_json::from_str::<DeferredInk>(pending) else { return Ok(()) };
    let mut changed = false;
    for owners in deferred.owners.values_mut() {
        for owner in owners {
            if owner.sheet == old {
                owner.sheet = new.to_string();
                changed = true;
            }
        }
    }
    if changed {
        let Ok(json) = serde_json::to_string(&deferred) else { return Ok(()) };
        if json.len() > gridcraft_model::ink::MAX_INK_DEFERRED_BYTES {
            return Err(IoError::TooLarge(format!(
                "the GridCraft ink deferred records would exceed the {} byte pending budget",
                gridcraft_model::ink::MAX_INK_DEFERRED_BYTES
            )));
        }
        wb.ink_pending = Some(std::sync::Arc::from(json));
    }
    Ok(())
}

fn image_fingerprint(image: &Image) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in image.data.iter() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn owner_sheet_matches(owner: &PendingOwner, sheet: &Sheet) -> bool {
    (owner.uid != 0 && sheet.uid.get() == owner.uid) || (owner.file_id != 0 && sheet.file_id == owner.file_id) || sheet.name == owner.sheet
}

fn owner_image_matches(owner: &PendingOwner, image: &Image) -> bool {
    image.id == owner.id
        && image.alt == owner.alt
        && image.mime == owner.mime
        && (owner.fingerprint == 0 && owner.data_len == 0 || (image.data.len() == owner.data_len && image_fingerprint(image) == owner.fingerprint))
}

impl InkSheetData {
    /// Whether a save needs the sheet: no textures, stroke extras or traces means nothing to keep.
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty() && self.ink.is_empty() && self.traces.is_empty()
    }
}

/// Whether `sheet` is GridCraft's own hidden ink sheet: veryHidden, named as ours (a numeric
/// suffix is possible when a sheet of that name exists), and carrying the marker in A1 (so a
/// person's sheet of that name is left alone).
pub fn is_ink_sheet(sheet: &Sheet) -> bool {
    sheet.visibility == Visibility::VeryHidden
        && sheet.name.starts_with(INK_SHEET_NAME)
        && sheet.cells.get(CellRef::new(0, 0)).and_then(|c| c.value.as_text()) == Some(INK_SHEET_MARKER)
}

/// A name for the sheet that no other sheet uses: `GridCraft Ink`, then `GridCraft Ink 2`, ….
/// The reader does not depend on the suffix (it looks for the marker), so this only keeps the
/// workbook valid.
/// A free name for the veryHidden ink sheet: one no worksheet in the model holds, and none a
/// preserved chart sheet holds either. `chart_sheet_usable` drops a preserved chart sheet whose
/// name a model sheet has taken, so naming the ink sheet after one would delete it on the save
/// that added it.
pub fn unique_name(wb: &Workbook) -> String {
    // Excel caps a sheet name at 31 characters and compares names without regard to case, which is
    // how `chart_sheet_usable` decides that a preserved chart sheet conflicts with a model sheet.
    let key = |name: &str| -> String { name.chars().take(31).map(|c| c.to_ascii_lowercase()).collect() };
    let chart_references = crate::passthrough::chart_referenced_sheet_names(wb);
    let taken = |name: &str| {
        let wanted = key(name);
        wb.sheet_index(name).is_some()
            || wb.preserved.as_ref().is_some_and(|p| p.sheets.iter().any(|s| key(&s.name) == wanted))
            || chart_references.iter().any(|n| key(n) == wanted)
    };
    if !taken(INK_SHEET_NAME) {
        return INK_SHEET_NAME.to_string();
    }
    (2..).map(|n| format!("{INK_SHEET_NAME} {n}")).find(|name| !taken(name)).unwrap_or_else(|| INK_SHEET_NAME.to_string())
}

/// Puts one value at `row`/`col` of the sheet the layout draws.
fn put(sheet: &mut Sheet, row: u32, col: u32, value: Value) {
    sheet.set_value(CellRef::new(row, col), value);
}

/// Builds the hidden sheet holding `data`. The caller adds it to the workbook it saves (and only
/// then), so the sheet exists in the file exactly while there is data for it.
pub fn build(name: &str, data: &InkSheetData) -> Sheet {
    let mut sheet = Sheet::new(name);
    sheet.visibility = Visibility::VeryHidden;
    put(&mut sheet, 0, 0, Value::text(INK_SHEET_MARKER));
    put(&mut sheet, 0, 1, Value::number(INK_SHEET_VERSION));
    for (col, title) in ["kind", "key", "name", "mime", "width", "height", "data"].iter().enumerate() {
        put(&mut sheet, 1, col as u32, Value::text(*title));
    }
    let mut row = 2;
    for texture in &data.textures {
        put(&mut sheet, row, 0, Value::text("texture"));
        put(&mut sheet, row, 1, Value::text(texture.id.as_str()));
        put(&mut sheet, row, 2, Value::text(texture.name.as_str()));
        put(&mut sheet, row, 3, Value::text(texture.mime.as_str()));
        put(&mut sheet, row, 4, Value::number(f64::from(texture.width)));
        put(&mut sheet, row, 5, Value::number(f64::from(texture.height)));
        let encoded = gridcraft_model::b64::encode(&texture.data);
        for (i, chunk) in encoded.as_bytes().chunks(CHUNK_CHARS).enumerate() {
            // The chunks are ASCII base64, so slicing the string by bytes is safe.
            let chunk = String::from_utf8_lossy(chunk);
            put(&mut sheet, row, 6 + i as u32, Value::text(chunk.as_ref()));
        }
        row += 1;
    }
    for (key, extras) in &data.ink {
        if extras.is_empty() {
            continue;
        }
        let Ok(json) = serde_json::to_string(extras) else { continue };
        put(&mut sheet, row, 0, Value::text("ink"));
        put(&mut sheet, row, 1, Value::text(key.as_str()));
        put(&mut sheet, row, 2, Value::text(json));
        if let Some(pressure) = extras.pressure.as_deref().filter(|p| !p.is_empty()) {
            let mut bytes = Vec::with_capacity(pressure.len() * 2);
            for sample in pressure {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            let encoded = gridcraft_model::b64::encode(&bytes);
            for (i, chunk) in encoded.as_bytes().chunks(CHUNK_CHARS).enumerate() {
                let chunk = String::from_utf8_lossy(chunk);
                put(&mut sheet, row, 3 + i as u32, Value::text(chunk.as_ref()));
            }
        }
        row += 1;
    }
    for (key, trace) in &data.traces {
        let Ok(json) = serde_json::to_vec(trace) else { continue };
        put(&mut sheet, row, 0, Value::text("trace"));
        put(&mut sheet, row, 1, Value::text(key.as_str()));
        let encoded = gridcraft_model::b64::encode(&json);
        for (i, chunk) in encoded.as_bytes().chunks(CHUNK_CHARS).enumerate() {
            let chunk = String::from_utf8_lossy(chunk);
            put(&mut sheet, row, 2 + i as u32, Value::text(chunk.as_ref()));
        }
        row += 1;
    }
    sheet
}

/// The hidden sheet's data as read, and what the read had to leave out: the caller turns the
/// messages into the workbook's read warnings so a partial recovery is never silent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedInkSheet {
    pub data: InkSheetData,
    pub warnings: Vec<String>,
    /// Whether every metadata row was admitted; a partial sheet must stay on disk so settings
    /// that did not fit are not lost when it is consumed.
    pub complete: bool,
}

fn warn_once(warnings: &mut Vec<String>, warned: &mut bool, message: impl FnOnce() -> String) {
    if !*warned {
        *warned = true;
        warnings.push(message());
    }
}

/// Reads the hidden sheet back. Anything malformed is skipped rather than refused: a damaged
/// extension must never stop a workbook from opening.
pub fn parse(sheet: &Sheet) -> Option<ParsedInkSheet> {
    const HEADER: [&str; 7] = ["kind", "key", "name", "mime", "width", "height", "data"];
    if !is_ink_sheet(sheet) || sheet.cells.get(CellRef::new(0, 1)).and_then(|c| c.value.as_f64()) != Some(INK_SHEET_VERSION) {
        return None;
    }
    if !HEADER.iter().enumerate().all(|(col, title)| sheet.cells.get(CellRef::new(1, col as u32)).and_then(|c| c.value.as_text()) == Some(*title)) {
        return None;
    }
    let mut rows: BTreeMap<u32, BTreeMap<u32, Value>> = BTreeMap::new();
    let all = gridcraft_core::RangeRef::new(CellRef::new(0, 0), CellRef::new(gridcraft_core::MAX_ROWS - 1, gridcraft_core::MAX_COLS - 1));
    for (at, cell) in sheet.cells.iter_range(all) {
        rows.entry(at.row).or_default().insert(at.col, cell.value.clone());
    }
    let mut data = InkSheetData::default();
    let mut warnings = Vec::new();
    // The store's total byte budget is spent as the sheet is read, so a sheet of many small
    // textures cannot grow the workbook past it any more than one huge texture can.
    let mut store_bytes = 0usize;
    let mut records_bytes = 0usize;
    let mut records_warned = false;
    let mut trace_attempts = 0usize;
    let mut trace_attempts_warned = false;
    let mut texture_attempts = 0usize;
    let mut texture_attempts_warned = false;
    let mut texture_store_warned = false;
    let mut texture_rows_warned = false;
    let pressure_limit = pressure_total_limit();
    let mut pressure_samples = 0usize;
    let mut metadata_warned = false;
    let mut trace_rows_warned = false;
    let mut complete = true;
    for (row_index, row) in &rows {
        if *row_index <= 1 {
            continue;
        }
        let text = |col: u32| -> Cow<'_, str> { row.get(&col).map(value_text).unwrap_or(Cow::Borrowed("")) };
        let chunks = |start: u32| -> Vec<Cow<'_, str>> { row.range(start..).map(|(_, v)| value_text(v)).filter(|t| !t.is_empty()).collect() };
        match text(0).as_ref() {
            "texture" if data.textures.len() < gridcraft_model::MAX_INK_TEXTURES => {
                let Some(width) = text(4).trim().parse::<u32>().ok() else { continue };
                let Some(height) = text(5).trim().parse::<u32>().ok() else { continue };
                let id = text(1);
                let mime = text(3);
                if id.len() != 32 || mime.len() > 1024 || data.textures.iter().any(|t| t.id.as_str() == id.as_ref()) {
                    continue;
                }
                // Collect the base64 chunks while counting, so an over-long payload is refused
                // before its string is ever built rather than after.
                let parts = chunks(6);
                let attempt_len: usize = parts.iter().map(|c| c.len()).sum();
                if texture_attempts.saturating_add(attempt_len) > MAX_INK_TEXTURE_ATTEMPTS {
                    complete = false;
                    warn_once(&mut warnings, &mut texture_attempts_warned, || {
                        format!(
                            "the GridCraft ink sheet's texture rows exceed the {MAX_INK_TEXTURE_ATTEMPTS}-byte attempt budget; the hidden sheet was kept and its ink data was not applied"
                        )
                    });
                    continue;
                }
                texture_attempts = texture_attempts.saturating_add(attempt_len);
                let Some(encoded) = join_base64(parts.iter().map(|c| c.as_ref()), MAX_INK_TEXTURE_BYTES) else { continue };
                let Some(bytes) = gridcraft_model::b64::decode(&encoded) else { continue };
                if !gridcraft_model::ink::fits_store(store_bytes, bytes.len()) {
                    complete = false;
                    warn_once(&mut warnings, &mut texture_store_warned, || {
                        format!(
                            "the GridCraft ink sheet's texture rows exceed the {} byte store budget; the hidden sheet was kept and its ink data was not applied",
                            gridcraft_model::ink::MAX_INK_TEXTURE_STORE_BYTES
                        )
                    });
                    continue;
                }
                let name = text(2);
                let Some(texture) = InkTexture::from_parts(id.to_string(), &name, &mime, std::sync::Arc::new(bytes), width, height) else {
                    continue;
                };
                if !data.textures.iter().any(|t| t.id == texture.id) {
                    store_bytes = store_bytes.saturating_add(texture.data.len());
                    data.textures.push(texture);
                }
            }
            "ink" if data.ink.len() < MAX_INK_ENTRIES => {
                let key = text(1);
                if key.is_empty() || key.chars().count() > MAX_KEY_CHARS {
                    continue;
                }
                let extras_text = text(2);
                if extras_text.len() > 64 * 1024 || records_bytes.saturating_add(extras_text.len()) > MAX_INK_SHEET_BYTES {
                    complete = false;
                    if !metadata_warned {
                        metadata_warned = true;
                        warnings.push(format!(
                            "the GridCraft ink sheet's metadata records exceed the {MAX_INK_SHEET_BYTES}-byte budget; the hidden sheet was kept and its ink data was not applied"
                        ));
                    }
                    continue;
                }
                let Ok(extras) = serde_json::from_str::<InkExtras>(&extras_text) else { continue };
                let parts = chunks(3);
                let mut pressure_dropped = false;
                let pressure = if parts.is_empty() {
                    None
                } else {
                    // A damaged or over-limit pressure list costs only the pressure: the stroke's
                    // texture, scale, tool and order still stand and are kept below.
                    let samples = join_base64(parts.iter().map(|c| c.as_ref()), gridcraft_model::MAX_INK_PRESSURE * 2)
                        .and_then(|encoded| gridcraft_model::b64::decode(&encoded))
                        .filter(|bytes| !bytes.is_empty() && bytes.len() % 2 == 0)
                        .map(|bytes| {
                            bytes
                                .as_chunks::<2>()
                                .0
                                .iter()
                                .map(|pair| u16::from_le_bytes(*pair).min(gridcraft_model::MAX_INK_PRESSURE_VALUE))
                                .collect::<Vec<u16>>()
                        });
                    match samples {
                        Some(samples) if pressure_samples.saturating_add(samples.len()) <= pressure_limit => {
                            pressure_samples += samples.len();
                            Some(samples)
                        }
                        Some(_) => {
                            pressure_dropped = true;
                            None
                        }
                        None => {
                            pressure_dropped = true;
                            None
                        }
                    }
                };
                if pressure_dropped {
                    warnings.push(format!(
                        "the GridCraft ink sheet's pressure data for stroke {key} was malformed or past the {pressure_limit}-sample limit; it was skipped and the stroke's other ink data was kept"
                    ));
                }
                records_bytes = records_bytes.saturating_add(extras_text.len()).saturating_add(pressure.as_ref().map_or(0, |p| p.len() * 2));
                let extras = InkExtras {
                    texture: extras.texture.filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
                    scale: extras
                        .scale
                        .filter(|s| s.is_finite() && *s > 0.0)
                        .map(|s| s.clamp(gridcraft_model::MIN_INK_TEXTURE_SCALE, gridcraft_model::MAX_INK_TEXTURE_SCALE)),
                    tool: extras.tool.filter(|t| !t.trim().is_empty() && t.chars().count() <= 32),
                    order: extras.order,
                    pressure,
                };
                if !extras.is_empty() {
                    data.ink.insert(key.to_string(), extras);
                }
            }
            "trace" if data.traces.len() < MAX_INK_ENTRIES => {
                let Some(key) = gridcraft_model::ink_guid(&text(1)) else { continue };
                let parts = chunks(2);
                let Some(encoded) = join_base64(parts.iter().map(|c| c.as_ref()), MAX_INK_TRACE_BYTES) else { continue };
                if trace_attempts.saturating_add(encoded.len()) > MAX_INK_TRACE_ATTEMPTS {
                    complete = false;
                    if !trace_attempts_warned {
                        trace_attempts_warned = true;
                        warnings.push(format!(
                            "the GridCraft ink sheet's trace rows exceed the {MAX_INK_TRACE_ATTEMPTS}-byte attempt budget; the later traces were skipped"
                        ));
                    }
                    continue;
                }
                trace_attempts = trace_attempts.saturating_add(encoded.len());
                let Some(bytes) = gridcraft_model::b64::decode(&encoded) else { continue };
                if bytes.len() > MAX_INK_TRACE_BYTES {
                    continue;
                }
                if records_bytes.saturating_add(bytes.len()) > MAX_INK_SHEET_BYTES {
                    complete = false;
                    if !records_warned {
                        records_warned = true;
                        warnings.push(format!(
                            "the GridCraft ink sheet's records exceed the {MAX_INK_SHEET_BYTES}-byte budget; the later traces were skipped"
                        ));
                    }
                    continue;
                }
                let Ok(mut trace) = serde_json::from_slice::<InkTrace>(&bytes) else { continue };
                if !valid_trace(&trace) {
                    continue;
                }
                records_bytes = records_bytes.saturating_add(bytes.len());
                trace.style.key = Some(key.clone());
                trace.style.texture = trace.style.texture.filter(|id| InkTexture::is_valid_id(id));
                trace.style.texture_scale = clamp_scale(trace.style.texture_scale).unwrap_or(1.0);
                data.traces.insert(key, trace);
            }
            "texture" => {
                complete = false;
                warn_once(&mut warnings, &mut texture_rows_warned, || {
                    format!(
                        "the GridCraft ink sheet's texture rows exceed the {} entry budget; the hidden sheet was kept and its ink data was not applied",
                        gridcraft_model::MAX_INK_TEXTURES
                    )
                });
            }
            "trace" => {
                complete = false;
                if !trace_rows_warned {
                    trace_rows_warned = true;
                    warnings.push(format!(
                        "the GridCraft ink sheet's trace rows exceed the {MAX_INK_ENTRIES}-entry budget; the hidden sheet was kept and its ink data was not applied"
                    ));
                }
            }
            "ink" => {
                complete = false;
                if !metadata_warned {
                    metadata_warned = true;
                    warnings.push(format!(
                        "the GridCraft ink sheet's metadata rows exceed the {MAX_INK_ENTRIES}-entry or {MAX_INK_SHEET_BYTES}-byte budget; the hidden sheet was kept so the omitted brush settings are not lost"
                    ));
                }
            }
            _ => return None,
        }
    }
    Some(ParsedInkSheet { data, warnings, complete })
}

pub(crate) fn extras_record_bytes(extras: &InkExtras) -> usize {
    serde_json::to_string(extras).map_or(usize::MAX, |s| s.len()).saturating_add(extras.pressure.as_ref().map_or(0, |p| p.len().saturating_mul(2)))
}

/// One trace record as the writer stores it and as it will measure after the InkML round trip.
pub(crate) fn trace_record_bytes(trace: &InkTrace) -> usize {
    let raw = serde_json::to_vec(trace).map_or(usize::MAX, |v| v.len());
    let restored = match crate::drawing::restored_text(&trace.text) {
        Some(text) => {
            let mut copy = trace.clone();
            copy.text = text;
            serde_json::to_vec(&copy).map_or(usize::MAX, |v| v.len())
        }
        None => raw,
    };
    raw.max(restored)
}

/// The bytes the writer's hidden sheet will hold for `data` under the reader's record budget.
pub(crate) fn records_bytes(data: &InkSheetData) -> usize {
    let extras = data.ink.values().fold(0usize, |total, extras| total.saturating_add(extras_record_bytes(extras)));
    data.traces.values().fold(extras, |total, trace| total.saturating_add(trace_record_bytes(trace)))
}

/// The cell's text without copying a shared string; numbers and booleans format small strings.
fn value_text(v: &Value) -> Cow<'_, str> {
    match v {
        Value::Empty => Cow::Borrowed(""),
        Value::Text(t) => Cow::Borrowed(t.as_ref()),
        Value::Array(a) => a.data.first().map(value_text).unwrap_or(Cow::Borrowed("")),
        other => other.to_text().map(Cow::Owned).unwrap_or(Cow::Borrowed("")),
    }
}

/// Whether the trace's point text is the `x,y;x,y` form the writer parses: every non-empty
/// segment has two finite coordinates within the sheet bound and at most [`MAX_TRACE_POINTS`].
fn valid_trace_points(text: &str) -> bool {
    const MAX_TRACE_POINTS: usize = 20_000;
    const MAX_TRACE_COORD: f64 = 1e7;
    let mut count = 0usize;
    for part in text.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        count += 1;
        if count > MAX_TRACE_POINTS {
            return false;
        }
        let Some((x, y)) = part.split_once(',') else { return false };
        let (Ok(x), Ok(y)) = (x.trim().parse::<f64>(), y.trim().parse::<f64>()) else { return false };
        if !x.is_finite() || !y.is_finite() || x.abs() > MAX_TRACE_COORD || y.abs() > MAX_TRACE_COORD {
            return false;
        }
    }
    count > 0
}

/// Whether a trace read from a hostile sheet has a usable anchor, rotation and point text. The
/// brush fields are clamped by [`InkStyle`]'s own deserializers.
fn valid_trace(trace: &InkTrace) -> bool {
    let a = &trace.anchor;
    a.cell.is_valid()
        && a.dx.is_finite()
        && a.dy.is_finite()
        && a.width.is_finite()
        && a.height.is_finite()
        && (0.0..=1e7).contains(&a.width)
        && (0.0..=1e7).contains(&a.height)
        && trace.rotation.is_finite()
        && !trace.text.is_empty()
        && trace.text.len() <= MAX_INK_TRACE_BYTES
        && valid_trace_points(&trace.text)
        && trace.fallback_pads.is_none_or(|pads| pads.iter().all(|v| v.is_finite() && (0.0..=12_000_000.0).contains(v)))
}

/// Joins the base64 chunks of one texture row, stopping as soon as they could carry more than
/// `max_bytes` decoded bytes: a hostile row is refused without building its string first.
fn join_base64<'a>(chunks: impl Iterator<Item = &'a str>, max_bytes: usize) -> Option<String> {
    let longest = max_bytes.div_ceil(3) * 4;
    let mut encoded = String::new();
    for chunk in chunks {
        if encoded.len().saturating_add(chunk.len()) > longest {
            return None;
        }
        encoded.push_str(chunk);
    }
    Some(encoded)
}

/// The scale a texture repeat may have: the same bounds the engine's pen accepts.
fn clamp_scale(scale: f32) -> Option<f32> {
    (scale.is_finite() && scale > 0.0).then(|| scale.clamp(gridcraft_model::MIN_INK_TEXTURE_SCALE, gridcraft_model::MAX_INK_TEXTURE_SCALE))
}

/// Which strokes InkML cannot carry whole: Fountain Pen and Brush Pen are byte-identical in the
/// file, so a stroke read back needs the subtype from here. A plain Pencil is `inkEffects=pencil`
/// in InkML; only a Pencil carrying an effect loses that marker (the texture replaces it).
fn tool_needs_extension(ink: &InkStyle) -> bool {
    match ink.tool {
        InkTool::FountainPen | InkTool::BrushPen => true,
        InkTool::Pencil => ink.effect.is_some(),
        InkTool::Pen | InkTool::Highlighter => false,
    }
}

/// The JSON name of a brush kind, as the hidden sheet stores it.
fn tool_name(tool: InkTool) -> &'static str {
    match tool {
        InkTool::Pen => "pen",
        InkTool::Pencil => "pencil",
        InkTool::Highlighter => "highlighter",
        InkTool::FountainPen => "fountainPen",
        InkTool::BrushPen => "brushPen",
    }
}

/// The brush a stored `tool` name means; `None` for a name this version does not know.
fn tool_from_name(name: &str) -> Option<InkTool> {
    Some(match name {
        "pen" => InkTool::Pen,
        "pencil" => InkTool::Pencil,
        "highlighter" => InkTool::Highlighter,
        "fountainPen" => InkTool::FountainPen,
        "brushPen" => InkTool::BrushPen,
        _ => return None,
    })
}

/// The number of points a stroke's `text` holds, counted as the InkML writer parses it.
fn stroke_point_count(shape: &Shape) -> usize {
    shape.text.split(';').filter(|point| !point.trim().is_empty()).count()
}

/// What a save must keep that the file format itself cannot: the imported textures, for each
/// stroke its texture id, repeat scale, brush subtype and draw order, and every native stroke's
/// editable trace, keyed by the stroke's stable `a16:creationId`. A pressure list shorter than
/// the stroke's points also rides here, since the InkML `F` channel holds one value per point.
/// `None` when the workbook has no textures and no native ink strokes.
pub fn from_workbook(wb: &Workbook) -> Option<InkSheetData> {
    let mut data = InkSheetData { textures: wb.ink_textures.clone(), ink: BTreeMap::new(), traces: BTreeMap::new() };
    let mut shape_keys = std::collections::HashSet::new();
    for sheet in &wb.sheets {
        for shape in &sheet.shapes {
            let Some(ink) = &shape.ink else { continue };
            // The same id the drawing writer emits: a stored key is normalised to canonical
            // lowercase, and a missing or malformed one becomes the shape's deterministic GUID.
            let key = crate::drawing::creation_id(shape);
            shape_keys.insert(key.clone());
            if shape.kind == ShapeKind::Ink {
                // Every native stroke keeps its editable trace here: an older GridCraft build
                // reads only the PNG fallback and writes it back as an ordinary picture, and the
                // fallback's `descr` names this key so the stroke can be rebuilt on reopen.
                data.traces.insert(
                    key.clone(),
                    InkTrace {
                        anchor: shape.anchor,
                        fill: shape.fill,
                        line: shape.line,
                        rotation: shape.rotation,
                        text: shape.text.clone(),
                        style: InkStyle { key: Some(key.clone()), ..ink.clone() },
                        fallback_pads: crate::drawing::fallback_pads(shape, sheet),
                    },
                );
            }
            let extras = InkExtras {
                texture: ink.texture.clone().filter(|id| InkTexture::is_valid_id(id)),
                scale: ink.texture.as_ref().and_then(|_| clamp_scale(ink.texture_scale)),
                // Excel drops the private brushProperty names, so the subtype (Fountain Pen and
                // Brush Pen are identical in InkML) and the draw order live here. Order 0 is the
                // default a single stroke needs no record for.
                tool: tool_needs_extension(ink).then(|| tool_name(ink.tool).to_string()),
                order: (ink.order > 0).then_some(ink.order),
                pressure: (!ink.pressure.is_empty() && ink.pressure.len() < stroke_point_count(shape)).then(|| ink.pressure.clone()),
            };
            if !extras.is_empty() {
                data.ink.insert(key, extras);
            }
        }
    }
    // A refused fallback picture's records travel with the workbook until its picture can be
    // recovered. Only a key that still has its fallback picture and has no stroke now gets them:
    // a recovered (or edited) stroke's trace and extras from the shapes above stay authoritative,
    // including fields the person cleared, and removing a picture drops its deferred records.
    if let Some(pending) = wb.ink_pending.as_deref()
        && let Ok(deferred) = serde_json::from_str::<DeferredInk>(pending)
    {
        let pictures: std::collections::HashSet<String> =
            wb.sheets.iter().flat_map(|s| s.images.iter()).filter_map(|img| fallback_key(&img.alt)).collect();
        let DeferredInk { traces, ink, mut pressure, owners } = deferred;
        let sheets: Vec<(&Sheet, std::collections::HashMap<u32, Vec<&Image>>)> = wb
            .sheets
            .iter()
            .map(|sheet| {
                let mut images: std::collections::HashMap<u32, Vec<&Image>> = std::collections::HashMap::new();
                for img in &sheet.images {
                    images.entry(img.id).or_default().push(img);
                }
                (sheet.as_ref(), images)
            })
            .collect();
        let owner_present = |key: &str| match owners.get(key) {
            Some(owners) => owners.iter().any(|owner| {
                sheets.iter().any(|(sheet, images)| {
                    owner_sheet_matches(owner, sheet)
                        && images.get(&owner.id).is_some_and(|imgs| imgs.iter().any(|img| owner_image_matches(owner, img)))
                })
            }),
            None => pictures.contains(key),
        };
        for (key, trace) in traces {
            if owner_present(&key) && !shape_keys.contains(&key) && !data.traces.contains_key(&key) {
                data.traces.insert(key, trace);
            }
        }
        for (key, mut extras) in ink {
            if owner_present(&key) && !shape_keys.contains(&key) && !data.ink.contains_key(&key) {
                if let Some(list) = pressure.remove(&key) {
                    extras.pressure = Some(list);
                }
                data.ink.insert(key, extras);
            }
        }
    }
    (!data.is_empty()).then_some(data)
}

/// A fresh shape key that is neither held nor reserved by an unconsumed trace key, recorded in
/// `used` so later strokes cannot mint it again.
fn fresh_shape_key(used: &mut std::collections::HashSet<String>, reserved: impl Fn(&str) -> bool, mut mint: impl FnMut() -> String) -> String {
    loop {
        let key = mint();
        if !used.contains(&key) && !reserved(&key) {
            used.insert(key.clone());
            return key;
        }
    }
}

fn recovered_style(trace: &InkTrace, extras: Option<&InkExtras>, key: &str) -> InkStyle {
    let mut style = InkStyle { key: Some(key.to_string()), ..trace.style.clone() };
    if let Some(extras) = extras {
        if let Some(id) = &extras.texture {
            style.texture = Some(id.clone());
        }
        if let Some(scale) = extras.scale {
            style.texture_scale = scale;
        }
        if let Some(tool) = extras.tool.as_deref().and_then(tool_from_name) {
            style.tool = tool;
        }
        if let Some(order) = extras.order {
            style.order = order;
        }
        if let Some(pressure) = &extras.pressure {
            style.pressure = pressure.clone();
        }
    }
    style
}

fn recovered_shape_pads_unless_deferred(
    already_deferred: bool,
    trace: &InkTrace,
    extras: Option<&InkExtras>,
    key: &str,
    anchor: Anchor,
    sheet: &Sheet,
) -> Option<[f32; 4]> {
    if already_deferred { None } else { recovered_shape_pads(trace, extras, key, anchor, sheet) }
}

fn recovered_shape_pads(trace: &InkTrace, extras: Option<&InkExtras>, key: &str, anchor: Anchor, sheet: &Sheet) -> Option<[f32; 4]> {
    let shape = Shape {
        id: 0,
        kind: ShapeKind::Ink,
        anchor,
        fill: trace.fill,
        line: trace.line,
        text: trace.text.clone(),
        format: Default::default(),
        rotation: trace.rotation,
        math: Default::default(),
        ink: Some(recovered_style(trace, extras, key)),
    };
    crate::drawing::fallback_pads(&shape, sheet)
}

/// The output record charge for one fallback picture, or zero when its key is already deferred.
fn recovered_output_cost(
    trace: &InkTrace,
    extras: Option<&InkExtras>,
    key: &str,
    anchor: Anchor,
    fallback_pads: Option<[f32; 4]>,
    already_deferred: bool,
) -> usize {
    if already_deferred {
        return 0;
    }
    recovered_record_bytes(trace, extras, key, anchor, fallback_pads)
}

/// Charges one distinct deferred key's output record, refusing a total past the reader's budget.
fn add_deferred_record(
    deferred_keys: &mut std::collections::BTreeSet<String>,
    promoted_keys: &std::collections::HashSet<String>,
    deferred_output: &mut usize,
    output_records: usize,
    key: &str,
    output_cost: usize,
) -> Result<(), IoError> {
    if deferred_keys.insert(key.to_string()) && !promoted_keys.contains(key) {
        *deferred_output = deferred_output.saturating_add(output_cost);
        if output_records.saturating_add(*deferred_output) > MAX_INK_SHEET_BYTES {
            return Err(IoError::TooLarge(format!(
                "the GridCraft ink sheet's deferred recovery records exceed the {MAX_INK_SHEET_BYTES}-byte budget"
            )));
        }
    }
    Ok(())
}

struct DeferredContext<'a> {
    used: &'a mut std::collections::HashSet<String>,
    picture_keys: &'a std::collections::HashSet<String>,
    traces: &'a mut BTreeMap<String, InkTrace>,
    ink: &'a mut BTreeMap<String, InkExtras>,
    deferred_keys: &'a mut std::collections::BTreeSet<String>,
    promoted_keys: &'a std::collections::HashSet<String>,
    deferred_output: &'a mut usize,
    output_records: usize,
}

impl DeferredContext<'_> {
    /// Gives a refused picture whose key collides with a live/promoted stroke a fresh deferred
    /// record, charging it before copying the trace/extras.
    fn defer_fresh(&mut self, key: &str, image: &mut Image, cost: usize) -> Result<String, IoError> {
        let fresh =
            fresh_shape_key(self.used, |k| self.traces.contains_key(k) || self.picture_keys.contains(k), || gridcraft_model::ink_creation_id(None));
        add_deferred_record(self.deferred_keys, self.promoted_keys, self.deferred_output, self.output_records, &fresh, cost)?;
        let trace_copy = self.traces.get(key).cloned();
        if let Some(trace) = trace_copy {
            self.traces.insert(fresh.clone(), trace);
        }
        let extras_copy = self.ink.get(key).cloned();
        if let Some(extras) = extras_copy {
            self.ink.insert(fresh.clone(), extras);
        }
        image.alt = fallback_descr(&fresh);
        Ok(fresh)
    }
}

fn recovered_record_bytes(trace: &InkTrace, extras: Option<&InkExtras>, key: &str, anchor: Anchor, fallback_pads: Option<[f32; 4]>) -> usize {
    let trace = InkTrace {
        anchor,
        fill: trace.fill,
        line: trace.line,
        rotation: trace.rotation,
        text: trace.text.clone(),
        style: recovered_style(trace, extras, key),
        fallback_pads,
    };
    let mut bytes = trace_record_bytes(&trace);
    let ink = &trace.style;
    let points = trace.text.split(';').filter(|p| !p.trim().is_empty()).count();
    let extras = InkExtras {
        texture: ink.texture.clone().filter(|id| InkTexture::is_valid_id(id)),
        scale: ink.texture.as_ref().and_then(|_| clamp_scale(ink.texture_scale)),
        tool: tool_needs_extension(ink).then(|| tool_name(ink.tool).to_string()),
        order: (ink.order > 0).then_some(ink.order),
        pressure: (!ink.pressure.is_empty() && ink.pressure.len() < points).then(|| ink.pressure.clone()),
    };
    if !extras.is_empty() {
        bytes = bytes.saturating_add(extras_record_bytes(&extras));
    }
    bytes
}

/// The deferred record keeps the raw trace anchor and style, with extras serialized separately.
fn deferred_record_bytes(trace: &InkTrace, extras: Option<&InkExtras>) -> usize {
    trace_record_bytes(trace).saturating_add(extras.map(extras_record_bytes).unwrap_or(0))
}

/// The bytes one recovered fallback picture clones from its trace and extras: the stroke's point
/// text, the brush's texture id and pressure list, and the extra pressure row when present.
fn recovery_bytes(trace: &InkTrace, extras: Option<&InkExtras>) -> usize {
    let style = &trace.style;
    let mut bytes = trace
        .text
        .len()
        .saturating_add(style.texture.as_ref().map_or(0, String::len))
        .saturating_add(style.key.as_ref().map_or(0, String::len))
        .saturating_add(style.pressure.len().saturating_mul(std::mem::size_of::<u16>()));
    if let Some(extras) = extras {
        bytes = bytes
            .saturating_add(extras.texture.as_ref().map_or(0, String::len))
            .saturating_add(extras.pressure.as_ref().map_or(0, |p| p.len().saturating_mul(std::mem::size_of::<u16>())));
    }
    bytes
}

/// What applying the hidden sheet's data did to the workbook: the warnings for fallback pictures
/// kept as pictures because the clone budget was spent, and how many pictures were refused.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecoveryOutcome {
    pub warnings: Vec<String>,
    pub refused_pictures: usize,
}

/// Puts the hidden sheet's data back on the workbook: the texture store, each stroke's texture,
/// repeat scale, brush subtype, draw order and pressure where its key matches, and any fallback
/// picture an older GridCraft saved back as an ordinary picture for a stroke whose trace is here.
/// Pictures past the workbook-wide clone budget stay pictures, and their distinct trace/extras
/// records are carried in [`Workbook::ink_pending`] so the writer emits them in its one ink sheet
/// and a later open can recover them without cloning or retaining a source sheet. Refuses the
/// open if those deferred records would themselves exceed the budget.
pub fn apply_to_workbook(wb: &mut Workbook, data: InkSheetData) -> Result<RecoveryOutcome, IoError> {
    let InkSheetData { textures, mut ink, mut traces } = data;
    wb.ink_textures = textures;
    let mut used: std::collections::HashSet<String> =
        wb.sheets.iter().flat_map(|s| s.shapes.iter()).filter_map(|s| s.ink.as_ref()?.key.clone()).collect();
    let live_keys = used.clone();
    let (_, max_trace_rows) = crate::write::ink_record_limits();
    // Every promoted picture becomes an Ink shape, and the writer emits one trace row per shape
    // (minting a fresh key when the picture's key is already held). Reserve those output rows
    // before replacing a picture so a save cannot end up past the reader's trace-row limit.
    let mut trace_keys: std::collections::HashSet<String> = wb
        .sheets
        .iter()
        .flat_map(|s| s.shapes.iter())
        .filter(|s| s.kind == ShapeKind::Ink && s.ink.is_some())
        .map(crate::drawing::creation_id)
        .collect();
    let mut outcome = RecoveryOutcome::default();
    let pressure_limit = pressure_total_limit();
    let mut pressure_samples = 0usize;
    let limit = recovered_bytes_limit();
    let mut recovered = 0usize;
    let mut over_budget = false;
    let mut over_trace_rows = false;
    let mut over_pressure = false;
    let mut deferred_keys = std::collections::BTreeSet::new();
    let mut promoted_keys = std::collections::HashSet::new();
    // A fallback picture with a hidden trace owns that key's metadata: keep it for the picture's
    // recovery decision instead of overlaying it on a live stroke that happens to share the key.
    let picture_keys: std::collections::HashSet<String> =
        wb.sheets.iter().flat_map(|s| s.images.iter()).filter_map(|img| fallback_key(&img.alt)).collect();
    let picture_owned = |key: &str| picture_keys.contains(key) && traces.contains_key(key);
    // Apply the hidden sheet's extras to existing strokes first and charge their final partial
    // pressure lists, so the recovery limit matches what the writer will count.
    for sheet in wb.sheets.iter_mut() {
        let sheet = std::sync::Arc::make_mut(sheet);
        for shape in &mut sheet.shapes {
            let key = shape.ink.as_ref().and_then(|i| i.key.clone());
            if let Some(key) = key.as_deref()
                && !picture_owned(key)
                && let Some(extras) = ink.get(key)
            {
                apply_extras(shape, extras);
            }
            let samples = shape
                .ink
                .as_ref()
                .filter(|ink| !ink.pressure.is_empty() && ink.pressure.len() < stroke_point_count(shape))
                .map_or(0, |ink| ink.pressure.len());
            if pressure_samples.saturating_add(samples) > pressure_limit {
                if let Some(ink) = shape.ink.as_mut() {
                    ink.pressure.clear();
                }
                if !over_pressure {
                    over_pressure = true;
                    outcome.warnings.push(format!(
                        "the GridCraft ink sheet's pressure data past the {pressure_limit}-sample limit was dropped; the stroke's trace and other extras were kept"
                    ));
                }
            } else {
                pressure_samples = pressure_samples.saturating_add(samples);
            }
        }
    }
    let mut output_records = from_workbook(wb).map_or(0, |data| records_bytes(&data));
    let mut deferred_output = 0usize;
    let mut over_serialized = false;
    let mut over_trace_bytes = false;
    let mut deferred_owners: BTreeMap<String, Vec<PendingOwner>> = BTreeMap::new();
    for sheet in wb.sheets.iter_mut() {
        let sheet = std::sync::Arc::make_mut(sheet);
        if traces.is_empty() || sheet.images.is_empty() {
            continue;
        }
        let mut kept = Vec::with_capacity(sheet.images.len());
        for mut image in std::mem::take(&mut sheet.images) {
            let key = fallback_key(&image.alt);
            let trace = key.as_deref().and_then(|k| traces.get(k));
            let (Some(key), Some(trace)) = (key, trace) else {
                kept.push(image);
                continue;
            };
            let stroke_origin = match padded_picture_pads(trace, &image.anchor, sheet) {
                Some(pads) => unpad_anchor(sheet, &image.anchor, pads),
                None => image.anchor,
            };
            let final_anchor = Anchor { width: trace.anchor.width, height: trace.anchor.height, ..stroke_origin };
            let extras = ink.get(&key);
            let cost = recovery_bytes(trace, extras);
            let already_deferred = deferred_keys.contains(&key);
            let recovered_pads = recovered_shape_pads_unless_deferred(already_deferred, trace, extras, &key, final_anchor, sheet);
            let output_cost = recovered_output_cost(trace, extras, &key, final_anchor, recovered_pads, already_deferred);
            let too_many_bytes = recovered.saturating_add(cost) > limit || already_deferred;
            let too_many_traces = trace_keys.len() >= max_trace_rows;
            let too_many_output =
                !already_deferred && output_records.saturating_add(deferred_output).saturating_add(output_cost) > MAX_INK_SHEET_BYTES;
            // Recovered extras (a texture id in particular) can make the final trace JSON larger
            // than the row the reader accepted. Refuse it before promotion so the save stays valid.
            let too_long_trace =
                !already_deferred && trace_record_bytes(&recovered_trace(trace, extras, &key, final_anchor, recovered_pads)) > MAX_INK_TRACE_BYTES;
            if too_many_bytes || too_many_traces || too_many_output || too_long_trace {
                outcome.refused_pictures = outcome.refused_pictures.saturating_add(1);
                let collides = live_keys.contains(&key) || promoted_keys.contains(&key);
                let deferred_key = if collides {
                    // Charge before cloning so repeated pictures naming a live/promoted key cannot
                    // grow memory past the budget.
                    let cost = deferred_record_bytes(trace, extras);
                    let mut deferred = DeferredContext {
                        used: &mut used,
                        picture_keys: &picture_keys,
                        traces: &mut traces,
                        ink: &mut ink,
                        deferred_keys: &mut deferred_keys,
                        promoted_keys: &promoted_keys,
                        deferred_output: &mut deferred_output,
                        output_records,
                    };
                    deferred.defer_fresh(&key, &mut image, cost)?
                } else {
                    if !already_deferred {
                        used.insert(key.clone());
                        let cost = deferred_record_bytes(trace, extras);
                        add_deferred_record(&mut deferred_keys, &promoted_keys, &mut deferred_output, output_records, &key, cost)?;
                    }
                    key.clone()
                };
                deferred_owners.entry(deferred_key).or_default().push(PendingOwner {
                    sheet: sheet.name.clone(),
                    uid: sheet.uid.get(),
                    file_id: sheet.file_id,
                    id: image.id,
                    alt: image.alt.clone(),
                    mime: image.mime.clone(),
                    data_len: image.data.len(),
                    fingerprint: image_fingerprint(&image),
                });
                recovery_warning(&mut outcome, &mut over_serialized, too_many_output, || {
                    format!(
                        "the GridCraft ink sheet's traced fallback pictures would exceed the {MAX_INK_SHEET_BYTES}-byte record budget; the pictures past it were kept as pictures"
                    )
                });
                recovery_warning(&mut outcome, &mut over_budget, too_many_bytes, || {
                    format!(
                        "the GridCraft ink sheet's traced fallback pictures would clone more than the {limit}-byte recovery budget; the pictures past it were kept as pictures"
                    )
                });
                recovery_warning(&mut outcome, &mut over_trace_rows, too_many_traces, || {
                    format!(
                        "the GridCraft ink sheet's traced fallback pictures would add more trace rows than the {max_trace_rows} the reader restores; the pictures past it were kept as pictures"
                    )
                });
                recovery_warning(&mut outcome, &mut over_trace_bytes, too_long_trace, || {
                    format!("a recovered fallback picture's trace would exceed the {MAX_INK_TRACE_BYTES}-byte per-record limit; the picture was kept")
                });
                kept.push(image);
                continue;
            }
            recovered = recovered.saturating_add(cost);
            output_records = output_records.saturating_add(output_cost);
            let mut shape = Shape {
                id: image.id,
                kind: ShapeKind::Ink,
                // The picture's anchor is where the older build left the stroke (possibly moved
                // since the trace was written); the trace supplies the editable points and their
                // bounds, since the points do not scale with the picture's box.
                anchor: final_anchor,
                fill: trace.fill,
                line: trace.line,
                text: trace.text.clone(),
                format: Default::default(),
                rotation: trace.rotation,
                math: Default::default(),
                ink: Some(InkStyle { key: Some(key.clone()), ..trace.style.clone() }),
            };
            if let Some(extras) = extras {
                apply_extras(&mut shape, extras);
            }
            let shape_key = if used.insert(key.clone()) {
                key.clone()
            } else {
                let fresh = fresh_shape_key(&mut used, |k| traces.contains_key(k), || gridcraft_model::ink_creation_id(None));
                if let Some(ink) = shape.ink.as_mut() {
                    ink.key = Some(fresh.clone());
                }
                fresh
            };
            let shape_samples = shape
                .ink
                .as_ref()
                .filter(|ink| !ink.pressure.is_empty() && ink.pressure.len() < stroke_point_count(&shape))
                .map_or(0, |ink| ink.pressure.len());
            if pressure_samples.saturating_add(shape_samples) > pressure_limit {
                if let Some(ink) = shape.ink.as_mut() {
                    ink.pressure.clear();
                }
                if !over_pressure {
                    over_pressure = true;
                    outcome.warnings.push(format!(
                        "the GridCraft ink sheet's pressure data past the {pressure_limit}-sample limit was dropped; the recovered stroke's trace and other extras were kept"
                    ));
                }
            } else {
                pressure_samples = pressure_samples.saturating_add(shape_samples);
            }
            trace_keys.insert(shape_key);
            promoted_keys.insert(key.clone());
            sheet.shapes.push(shape);
        }
        sheet.images = kept;
    }
    // Carry the records of refused pictures whose key no stroke holds; one copy per distinct
    // trace, charged against the same budget so a hostile file cannot grow deferred memory
    // without bound. If they cannot fit, refuse the open instead of discarding them.
    let mut deferred = DeferredInk::default();
    let mut deferred_bytes = 0usize;
    let deferred_limit = deferred_bytes_limit();
    for key in deferred_keys {
        let trace = traces.remove(&key);
        let extras = ink.remove(&key);
        if trace.is_none() && extras.is_none() {
            continue;
        }
        if let Some(owners) = deferred_owners.remove(&key) {
            deferred.owners.insert(key.clone(), owners);
        }
        let cost = trace.as_ref().map_or(0, |t| recovery_bytes(t, extras.as_ref()));
        deferred_bytes = deferred_bytes.saturating_add(cost).saturating_add(512);
        if deferred_bytes > deferred_limit {
            return Err(IoError::TooLarge(format!("the GridCraft ink sheet's deferred recovery records exceed the {deferred_limit}-byte budget")));
        }
        if let Some(trace) = trace {
            if !trace_keys.contains(&key) && trace_keys.len() >= max_trace_rows {
                return Err(IoError::TooLarge(format!(
                    "the GridCraft ink sheet's deferred recovery records would add more trace rows than the {max_trace_rows} the reader restores"
                )));
            }
            trace_keys.insert(key.clone());
            deferred.traces.insert(key.clone(), trace);
        }
        if let Some(mut extras) = extras {
            if let Some(list) = extras.pressure.take() {
                if pressure_samples.saturating_add(list.len()) <= pressure_limit {
                    pressure_samples = pressure_samples.saturating_add(list.len());
                    deferred.pressure.insert(key.clone(), list);
                } else {
                    if let Some(trace) = deferred.traces.get_mut(&key) {
                        trace.style.pressure.clear();
                    }
                    if !over_pressure {
                        over_pressure = true;
                        outcome.warnings.push(format!(
                            "the GridCraft ink sheet's deferred pressure data past the {pressure_limit}-sample limit was dropped; the trace and other extras were kept"
                        ));
                    }
                }
            }
            deferred.ink.insert(key.clone(), extras);
        }
    }
    if !deferred.traces.is_empty() || !deferred.ink.is_empty() {
        let json =
            serde_json::to_string(&deferred).map_err(|e| IoError::Format(format!("could not store the GridCraft ink deferred records: {e}")))?;
        if json.len() > deferred_limit {
            return Err(IoError::TooLarge(format!("the GridCraft ink sheet's deferred recovery records exceed the {deferred_limit}-byte budget")));
        }
        wb.ink_pending = Some(std::sync::Arc::from(json));
    }
    Ok(outcome)
}

/// Applies one stroke's GridCraft-only extras over its own brush record.
fn recovery_warning(outcome: &mut RecoveryOutcome, flag: &mut bool, condition: bool, message: impl FnOnce() -> String) {
    if condition && !*flag {
        *flag = true;
        outcome.warnings.push(message());
    }
}

/// The final trace representation after recovered extras are applied to it.
fn recovered_trace(trace: &InkTrace, extras: Option<&InkExtras>, key: &str, anchor: Anchor, fallback_pads: Option<[f32; 4]>) -> InkTrace {
    InkTrace { anchor, style: recovered_style(trace, extras, key), fallback_pads, ..trace.clone() }
}

/// Removes the raster padding a padded fallback picture added around the stroke origin.
fn unpad_anchor(sheet: &Sheet, a: &Anchor, pads: [f32; 4]) -> Anchor {
    let x1 = (sheet.col_left(a.cell.col) + f64::from(a.dx) + f64::from(pads[0])).max(0.0);
    let y1 = (sheet.row_top(a.cell.row) + f64::from(a.dy) + f64::from(pads[1])).max(0.0);
    let (col, row) = (sheet.col_at(x1), sheet.row_at(y1));
    Anchor {
        cell: CellRef::new(row, col),
        dx: (x1 - sheet.col_left(col)) as f32,
        dy: (y1 - sheet.row_top(row)) as f32,
        width: a.width,
        height: a.height,
        mode: a.mode,
    }
}

fn apply_extras(shape: &mut Shape, extras: &InkExtras) {
    let Some(ink) = shape.ink.as_mut() else { return };
    if let Some(id) = &extras.texture {
        ink.texture = Some(id.clone());
    }
    if let Some(scale) = extras.scale {
        ink.texture_scale = scale;
    }
    if let Some(tool) = extras.tool.as_deref().and_then(tool_from_name) {
        ink.tool = tool;
    }
    if let Some(order) = extras.order {
        ink.order = order;
    }
    if let Some(pressure) = &extras.pressure {
        ink.pressure = pressure.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::{fallback_descr, fallback_key, fresh_shape_key, join_base64};

    /// Base64 chunks are joined only while they fit the byte cap, so an over-long payload is
    /// refused while it is collected rather than after its string is built.
    #[test]
    fn base64_chunks_are_refused_past_the_byte_cap() {
        // Six bytes encode to eight characters: two four-character chunks fit, a ninth does not.
        assert_eq!(join_base64(["AAAA", "AAAA"].into_iter(), 6).as_deref(), Some("AAAAAAAA"));
        assert_eq!(join_base64(["AAAA", "AAAA", "A"].into_iter(), 6), None);
        assert_eq!(join_base64(["AAAAA", "AAAA"].into_iter(), 6), None, "refused as soon as the cap is passed");
        assert_eq!(join_base64(std::iter::empty(), 6).as_deref(), Some(""));
    }

    /// A minted replacement key skips both held keys and keys reserved by unconsumed traces.
    #[test]
    fn a_minted_shape_key_avoids_used_and_reserved_trace_keys() {
        let mut used: std::collections::HashSet<String> = ["A".to_string()].into();
        let mut offered = ["A", "K", "X"].into_iter();
        let key = fresh_shape_key(&mut used, |k| k == "K", || offered.next().unwrap().to_string());
        assert_eq!(key, "X");
        assert!(used.contains("X"));
    }

    /// The fallback picture's `descr` names a canonical stroke key; any other alt text is not one.
    #[test]
    fn a_fallback_picture_descr_names_the_stroke_key() {
        let key = "{11111111-2222-3333-4444-555555555555}";
        assert_eq!(fallback_key(&fallback_descr(key)).as_deref(), Some(key));
        assert_eq!(fallback_key("a picture"), None);
        assert_eq!(fallback_key("gridcraft:ink:not-a-guid"), None);
    }
}
