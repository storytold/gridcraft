use std::fmt;

use craft_metafile::Picture;

use crate::{MetafileDiagnostics, MetafileError, MetafileFormat, RenderLimits, detect_format};

/// A metafile that was parsed once and can be placed again at another size.
///
/// The source bytes are not kept. `craft-metafile`'s picture is private, so
/// callers cannot depend on its types; the future rasterizer in this crate
/// reads it directly.
pub struct ParsedMetafile {
    format: MetafileFormat,
    picture: Picture,
    diagnostics: MetafileDiagnostics,
    /// The container carries valid EMF+ records in GDICOMMENTs (EMF+ Only or Dual).
    has_emfplus: bool,
    /// Classic BITBLT/STRETCHBLT/STRETCHDIBITS records the parser actually
    /// played (outside a skipped dual fallback) whose ROP is exactly
    /// `0x00AA0029` — the ternary operation "D" (destination unchanged,
    /// MS-RDPEGDI ROP3 index 0xAA), so dropping it loses nothing whatever the
    /// source bitmap is. Only these may account for counted
    /// `unplayed_raster_ops` (GC-EMF-008-R1, GC-F008).
    emfplus_stub_bitblts: usize,
    /// The record walk behind the fields above was structurally sound: every
    /// EMF+ comment's `cbData` fits its record, every internal EMF+ record
    /// walk consumed its payload, no nested-metafile image object could add
    /// losses the classic walk cannot see, and the top-level walk reached
    /// EOF (or the exact end of file) without a malformed size. When false,
    /// no loss accounting from this scan is trusted.
    emfplus_scan_sound: bool,
    /// A played classic blit record carried a ROP the parser counts as
    /// unplayed for a reason other than the neutral stub above. Its presence
    /// blocks the stub exemption regardless of counts.
    emfplus_other_unplayed: bool,
    /// A well-formed record whose placement the pinned parser can only
    /// approximate (sheared DrawImagePoints, destination-dependent ROPs):
    /// refusal is fail-closed but the reason is *unsupported rendering*,
    /// not structural damage (GC-EMF-012 E3).
    unsupported_rendering: bool,
}

impl ParsedMetafile {
    pub fn format(&self) -> MetafileFormat {
        self.format
    }

    /// The picture frame in points, when the file states a usable one.
    pub fn frame_size(&self) -> Option<(f32, f32)> {
        self.picture.has_size().then_some((self.picture.width, self.picture.height))
    }

    /// Items the reader kept, in paint order.
    pub fn item_count(&self) -> usize {
        self.picture.items.len()
    }

    /// Whether the picture holds any text item (so a caller can decide whether font
    /// resolution is needed at all before paying for it).
    pub fn has_text(&self) -> bool {
        self.picture.items.iter().any(|item| matches!(item, craft_metafile::Item::Text(_)))
    }

    pub fn diagnostics(&self) -> MetafileDiagnostics {
        self.diagnostics
    }

    /// Whether the file carries valid EMF+ records (GDICOMMENT "EMF+" whose
    /// `cbData` covers the identifier and fits inside its own record),
    /// whether or not it also has a classic fallback (dual). The parser
    /// plays the EMF+ records and, in dual files, skips the classic ones
    /// except inside EmfPlusGetDC windows.
    pub fn has_emfplus(&self) -> bool {
        self.has_emfplus
    }

    /// How many classic blit records the parser played whose ROP is exactly
    /// `0x00AA0029` ("D": destination unchanged). Records inside a skipped
    /// dual fallback are not counted: the parser never played them, so they
    /// cannot account for a counted unplayed op. See
    /// [`Self::ensure_complete`].
    pub fn emfplus_stub_bitblts(&self) -> usize {
        self.emfplus_stub_bitblts
    }

    /// Whether the EMF+ record scan was structurally sound (see the field
    /// docs in this type). For WMF this reports the record-boundary walk
    /// (`scan_wmf`): every record fits the file and the walk terminates.
    pub fn emfplus_scan_sound(&self) -> bool {
        self.emfplus_scan_sound
    }

    /// Whether a played classic blit carried a non-neutral ROP the parser
    /// counts as unplayed. Blocks the stub exemption regardless of counts.
    pub fn emfplus_other_unplayed(&self) -> bool {
        self.emfplus_other_unplayed
    }

    /// Whether a well-formed record needs rendering the pinned parser can
    /// only approximate (sheared placement, destination-dependent ROP):
    /// refused fail-closed, but reported as unsupported rendering rather
    /// than structural damage (GC-EMF-012 E3).
    pub fn unsupported_rendering(&self) -> bool {
        self.unsupported_rendering
    }

    /// The strict contract for the first integration: refuse a picture with
    /// any reported loss instead of drawing it as if it were complete.
    ///
    /// This says nothing about whether a rasterizer can draw every item; that
    /// is checked separately when rasterization exists.
    pub fn ensure_complete(&self) -> Result<(), MetafileError> {
        let d = &self.diagnostics;
        // GDI+ writes a classic stub BITBLT (ROP 0x00AA0029) after the EMF+
        // content of every EMF+ Only file; the parser plays the EMF+ records
        // fully and counts that stub as an unplayed raster op. Rejecting the
        // whole picture for it would make every GDI+ Only file unrenderable.
        // The exemption is positional, not a count coincidence
        // (GC-EMF-008-R1, GC-F008): the scan replays the parser's own
        // played/skipped state (dual flag from the EMF+ header record,
        // GetDC windows) and accounts a counted op only when the record the
        // parser played for it is a proven neutral stub, the scan found no
        // other played unplayed-producing blit, and the walk was sound.
        // A stub sitting in a skipped dual fallback therefore cannot launder
        // a genuine unsupported ROP played inside a GetDC window. Counts
        // stay visible in `diagnostics`.
        let emfplus_stub = self.emfplus_scan_sound
            && !self.emfplus_other_unplayed
            && !self.unsupported_rendering
            && self.has_emfplus
            && self.emfplus_stub_bitblts > 0
            && d.unplayed_raster_ops as usize == self.emfplus_stub_bitblts
            && d.skipped_records == 0
            && !d.truncated
            && d.dropped_images == 0
            && d.ignored_clips == 0;
        // For EMF the parser stops at the first malformed record size without
        // a diagnostic; a structurally unsound walk therefore refuses even
        // when every counter happens to read zero. The WMF walk is sound
        // only when every record fits and the walk terminates.
        let walk_sound = self.emfplus_scan_sound;
        if (d.is_complete() && walk_sound && !self.unsupported_rendering) || emfplus_stub {
            Ok(())
        } else {
            let reason = if !walk_sound {
                "the record walk is structurally unsound"
            } else if self.unsupported_rendering {
                "the picture requires rendering the parser cannot represent exactly"
            } else {
                "the reader reported losses"
            };
            Err(MetafileError::Incomplete(self.diagnostics, reason))
        }
    }

    pub(crate) fn picture(&self) -> &Picture {
        &self.picture
    }
}

impl fmt::Debug for ParsedMetafile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedMetafile")
            .field("format", &self.format)
            .field("frame_size", &self.frame_size())
            .field("items", &self.picture.items.len())
            .field("diagnostics", &self.diagnostics)
            .field("has_emfplus", &self.has_emfplus)
            .field("emfplus_stub_bitblts", &self.emfplus_stub_bitblts)
            .field("emfplus_scan_sound", &self.emfplus_scan_sound)
            .field("emfplus_other_unplayed", &self.emfplus_other_unplayed)
            .field("unsupported_rendering", &self.unsupported_rendering)
            .finish()
    }
}

/// Detects the format, enforces the encoded cap, parses the metafile and
/// records its diagnostics.
///
/// A successful return means the header and records were readable. It does
/// not mean the picture is complete ([`ParsedMetafile::ensure_complete`]) or
/// that it can be rendered.
pub fn parse(bytes: &[u8], limits: &RenderLimits) -> Result<ParsedMetafile, MetafileError> {
    limits.check_encoded_len(bytes.len())?;
    let format = detect_format(bytes)?;
    let picture = craft_metafile::parse(bytes).map_err(parse_error)?;
    let diagnostics = MetafileDiagnostics::from_picture(&picture);
    let scan = if format == MetafileFormat::Emf {
        scan_emfplus(bytes)
    } else {
        EmfPlusScan { has_emfplus: false, played_stubs: 0, sound: scan_wmf(bytes), other_unplayed: false, unsupported: false }
    };
    Ok(ParsedMetafile {
        format,
        picture,
        diagnostics,
        has_emfplus: scan.has_emfplus,
        emfplus_stub_bitblts: scan.played_stubs,
        emfplus_scan_sound: scan.sound,
        emfplus_other_unplayed: scan.other_unplayed,
        unsupported_rendering: scan.unsupported,
    })
}

/// Outcome of [`scan_emfplus`].
#[derive(Clone, Copy, Debug)]
struct EmfPlusScan {
    has_emfplus: bool,
    played_stubs: usize,
    /// Structural soundness of the walk (see [`ParsedMetafile::emfplus_scan_sound`]).
    sound: bool,
    /// A played blit carried a non-neutral ROP the parser counts as unplayed.
    other_unplayed: bool,
    /// A well-formed record needs rendering the parser can only approximate.
    unsupported: bool,
}

/// The neutral stub ROP: ternary index 0xAA is the Boolean operation "D"
/// (destination unchanged) for every source/pattern bit (MS-RDPEGDI
/// ROP3_OPERATION_INDEX), so a played record carrying it changes nothing
/// whatever bitmap it names — the source fields need no checking.
const ROP_NEUTRAL_D: u32 = 0x00AA_0029;
/// Source-less ROPs the parser plays as fills (PATCOPY, BLACKNESS, WHITENESS).
const ROP_PLAYED_FILLS: [u32; 3] = [0x00F0_0021, 0x0000_0042, 0x00FF_0062];
/// The only source ROP the parser plays exactly: SRCCOPY.
const ROP_PLAYED_COPIES: [u32; 1] = [0x00CC_0020];
/// Destination-dependent ROPs the parser only approximates over white paper
/// (SRCAND, SRCPAINT, SRCINVERT): the pinned parser clears white (SRCAND)
/// or black (SRCPAINT/SRCINVERT) source pixels and draws the rest as a copy,
/// which is not the ternary operation against the real destination. They
/// are recorded as losses (CR-001) rather than accepted as exact copies.
const ROP_APPROXIMATED: [u32; 3] = [0x0088_00C6, 0x00EE_0086, 0x0066_0046];
/// "EMF+" identifier in a GDICOMMENT record.
const EMF_PLUS_SIGNATURE: u32 = 0x2B46_4D45;
/// Classic EMF record types that emit drawing items in the pinned parser
/// (`emf.rs` record dispatch): paths, shapes, text and image blits. Used
/// only for the EMF+ Only mitigation in [`scan_emfplus`].
const CLASSIC_DRAWING_TYPES: [u32; 32] =
    [2, 3, 4, 5, 6, 7, 8, 42, 43, 44, 45, 46, 47, 54, 62, 63, 64, 76, 77, 80, 81, 83, 84, 85, 86, 87, 88, 89, 90, 91, 108, 114];

/// Whether a ternary ROP reads the source bitmap (its index byte must differ
/// when the source bit flips) — the same test the pinned parser applies.
fn rop_uses_source(rop: u32) -> bool {
    let table = (rop >> 16) & 0xFF;
    ((table >> 2) ^ table) & 0x33 != 0
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlitClass {
    /// ROP 0x00AA0029: destination unchanged; losing it loses nothing.
    NeutralStub,
    /// The parser plays this ROP exactly (a fill or a copy it implements).
    Played,
    /// The parser counts this ROP as unplayed (or draws a copy for it): a
    /// genuine loss the stub accounting must not hide.
    OtherLoss,
}

fn classify_rop(rop: u32) -> BlitClass {
    if rop == ROP_NEUTRAL_D {
        BlitClass::NeutralStub
    } else if ROP_PLAYED_FILLS.contains(&rop) || ROP_PLAYED_COPIES.contains(&rop) {
        BlitClass::Played
    } else if !rop_uses_source(rop) {
        // No source: the parser's fill path counts it unplayed (the three
        // played fills were handled above).
        BlitClass::OtherLoss
    } else {
        // Uses a source but is not one of the four the parser plays exactly:
        // a kept bitmap is drawn as a plain copy and counted unplayed.
        BlitClass::OtherLoss
    }
}

/// Reads a little-endian `u32` at `at` without wrapping.
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    bytes.get(at..end).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)
}

/// Whether `flags` names an image object whose continued assembly is pending.
fn pending_image(partial: &Option<PartialObject>, flags: u16) -> bool {
    partial.as_ref().is_some_and(|p| p.kind == 5 && p.id == flags & 0xFF)
}

/// DrawImage (0x401A): reject a draw against a pending image assembly.
fn scan_draw_image(flags: u16, partial: &Option<PartialObject>, scan: &mut EmfPlusScan) {
    if pending_image(partial, flags) {
        scan.sound = false;
    }
}

/// DrawImagePoints (0x401B): the pinned parser draws the image into the
/// bounding rectangle of the destination parallelogram (emfplus.rs
/// draw_image_points), losing any shear; only an axis-aligned placement
/// (right corner level with the left, bottom-left corner vertically below
/// it) is represented exactly. Unreadable/non-finite points lose the image
/// silently. The parser also ignores the E-bit effect and reads three points
/// regardless of the declared Count.
fn scan_draw_image_points(flags: u16, data: &[u8], partial: &Option<PartialObject>, scan: &mut EmfPlusScan) {
    if pending_image(partial, flags) {
        scan.sound = false;
    }
    if flags & 0x2000 != 0 {
        scan.unsupported = true;
    }
    if u32_at(data, 24) != Some(3) {
        scan.sound = false;
        return;
    }
    let compressed = flags & 0x4000 != 0;
    let pt = |i: usize| -> Option<(f64, f64)> {
        if compressed {
            let at = 28usize.checked_add(i.checked_mul(4)?)?;
            let x = i16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?);
            let y = i16::from_le_bytes(data.get(at + 2..at + 4)?.try_into().ok()?);
            Some((f64::from(x), f64::from(y)))
        } else {
            let at = 28usize.checked_add(i.checked_mul(8)?)?;
            let x = f32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?);
            let y = f32::from_le_bytes(data.get(at + 4..at + 8)?.try_into().ok()?);
            (x.is_finite() && y.is_finite()).then_some((f64::from(x), f64::from(y)))
        }
    };
    match (pt(0), pt(1), pt(2)) {
        (Some(p0), Some(p1), Some(p2)) if p1.1 == p0.1 && p2.0 == p0.0 => {}
        _ => scan.unsupported = true,
    }
}

/// Record walk mirroring the pinned parser (`emf::parse` + `emfplus::Plus`):
/// valid GDICOMMENT ("EMF+") payloads replay the dual flag (EMF+ header
/// record 0x4001, flag bit 0) and GetDC windows (record 0x4004 opens one,
/// any other EMF+ record closes it, entering a comment closes it), so a
/// classic blit is classified only when the parser would have played it —
/// never inside a skipped dual fallback. All offset arithmetic is checked
/// (sound on 32-bit targets such as wasm32, where a huge record size would
/// wrap a plain addition).
fn scan_emfplus(bytes: &[u8]) -> EmfPlusScan {
    fn u32le(bytes: &[u8], at: usize) -> Option<u32> {
        let end = at.checked_add(4)?;
        bytes.get(at..end).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)
    }
    fn u16le(bytes: &[u8], at: usize) -> Option<u16> {
        let end = at.checked_add(2)?;
        bytes.get(at..end).and_then(|b| b.try_into().ok()).map(u16::from_le_bytes)
    }
    // u32 -> usize without a truncating cast; impossible on 32/64-bit targets,
    // but the fallback keeps the walk unsound rather than wrong.
    fn to_usize(v: u32) -> Option<usize> {
        usize::try_from(v).ok()
    }
    let unsound = EmfPlusScan { has_emfplus: false, played_stubs: 0, sound: false, other_unplayed: false, unsupported: false };
    let Some(header) = u32le(bytes, 4).and_then(to_usize) else { return unsound };
    let mut pos = header.max(88);
    if pos > bytes.len() {
        return unsound;
    }
    let records_start = pos;
    let mut scan = EmfPlusScan { has_emfplus: false, played_stubs: 0, sound: true, other_unplayed: false, unsupported: false };
    let mut dual = false;
    let mut saw_plus_header = false;
    let mut gdi_window = false;
    // The one continued EMF+ object the parser assembles at a time:
    // (object id, kind, declared total bytes).
    let mut partial: Option<PartialObject> = None;
    let mut reached_end = false;
    while pos < bytes.len() {
        let (Some(typ), Some(size32)) = (u32le(bytes, pos), pos.checked_add(4).and_then(|o| u32le(bytes, o))) else {
            scan.sound = false;
            break;
        };
        let Some(size) = to_usize(size32) else {
            scan.sound = false;
            break;
        };
        let Some(end) = pos.checked_add(size) else {
            scan.sound = false;
            break;
        };
        if size < 8 || !size.is_multiple_of(4) || end > bytes.len() {
            scan.sound = false;
            break;
        }
        if typ == 14 {
            // EMR_EOF carries reserved1/reserved2/cbData after the record
            // header: a bare 8-byte header is a truncated terminator, not a
            // complete walk (CR-009).
            if size < 20 {
                scan.sound = false;
                break;
            }
            reached_end = true;
            break;
        }
        let record = &bytes[pos..end];
        if typ == 70 && record.len() >= 16 && u32le(record, 12) == Some(EMF_PLUS_SIGNATURE) {
            // GDICOMMENT: cbData covers identifier + data and must fit the
            // record (checked: 12 + cbData may overflow on 32-bit).
            let cb = u32le(record, 8).and_then(to_usize);
            let cb_fits = cb.is_some_and(|cb| cb >= 4 && 12usize.checked_add(cb).is_some_and(|need| need <= size));
            if cb_fits {
                scan.has_emfplus = true;
                // Bytes past the declared comment data inside the record are
                // played by the parser (it reads to the record end); zero
                // padding is harmless, anything else makes the walk unsound
                // for accounting purposes.
                if let Some(cb) = cb
                    && let Some(declared_end) = 12usize.checked_add(cb)
                    && declared_end < size
                    && record.get(declared_end..size).is_some_and(|pad| pad.iter().any(|b| *b != 0))
                {
                    scan.sound = false;
                }
            } else {
                scan.sound = false;
            }
            // Replay the comment's EMF+ records exactly as the parser walks
            // them (payload = record bytes after the identifier), tracking
            // dual/GetDC and nested-metafile image objects.
            gdi_window = false;
            let payload = &record[16..];
            let mut p = 0usize;
            while p < payload.len() {
                let rest = &payload[p..];
                if rest.iter().all(|b| *b == 0) {
                    break; // zero padding: the parser's loop also stops here
                }
                let (Some(ptyp), Some(pflags), Some(psize32), Some(pdsize32)) = (
                    u16le(payload, p),
                    p.checked_add(2).and_then(|o| u16le(payload, o)),
                    p.checked_add(4).and_then(|o| u32le(payload, o)),
                    p.checked_add(8).and_then(|o| u32le(payload, o)),
                ) else {
                    scan.sound = false;
                    break;
                };
                let (Some(psize), Some(pdsize)) = (to_usize(psize32), to_usize(pdsize32)) else {
                    scan.sound = false;
                    break;
                };
                let data_end = p.checked_add(12).and_then(|o| o.checked_add(pdsize));
                if psize < 12 || pdsize > psize - 12 || data_end.is_none_or(|e| e > payload.len()) {
                    // The parser abandons the rest of this comment here.
                    scan.sound = false;
                    break;
                }
                let data_end = data_end.unwrap_or(usize::MAX);
                let pdata = &payload[p + 12..data_end];
                gdi_window = false;
                match ptyp {
                    0x4001 => {
                        // The first EMF+ header must be the first record after
                        // the EMF header (MS-EMFPLUS 2.3.1.2): classic drawing
                        // records played before it are extra content the
                        // pinned parser draws before learning the mode.
                        if !saw_plus_header && !(pos == records_start && p == 0) {
                            scan.sound = false;
                        }
                        saw_plus_header = true;
                        dual = pflags & 1 != 0;
                    }
                    0x4004 => gdi_window = true,
                    0x4008 => {
                        scan_object(&mut partial, pflags, pdata, &mut scan.sound);
                    }
                    0x401A => scan_draw_image(pflags, &partial, &mut scan),
                    0x401B => scan_draw_image_points(pflags, pdata, &partial, &mut scan),
                    _ => {}
                }
                let Some(next) = p.checked_add(psize) else {
                    scan.sound = false;
                    break;
                };
                if next > payload.len() {
                    // The record was played (its data fits) but its declared
                    // size runs past the comment: structurally unsound.
                    scan.sound = false;
                    break;
                }
                p = next;
            }
        } else if !dual || gdi_window {
            // A classic record the parser plays: classify blit ROPs only —
            // the only played records that can add to unplayed_raster_ops
            // (a kept bitmap drawn as a copy for an unplayed ROP counts, as
            // does a source-less fill for a ROP that is not a played fill).
            // A source ROP outside the played copies counts only when the
            // record carries bits the handler can decode (bit count at 96
            // for 76/77, at 60 for 81): a bit-less record there draws
            // nothing and counts nothing. Source-less losses count at the
            // ROP field alone.
            let classify_at = |rop_at: usize, bits_at: usize| -> Option<(u32, BlitClass)> {
                let rop = u32le(record, rop_at)?;
                match classify_rop(rop) {
                    BlitClass::OtherLoss if rop_uses_source(rop) && !u32le(record, bits_at).is_some_and(|n| n > 0) => None,
                    class => Some((rop, class)),
                }
            };
            let class = match typ {
                76 | 77 if size >= 44 => classify_at(40, 96),
                81 if size >= 72 => classify_at(68, 60),
                _ => None,
            };
            match class {
                Some((_, BlitClass::NeutralStub)) => scan.played_stubs = scan.played_stubs.saturating_add(1),
                Some((rop, BlitClass::OtherLoss)) => {
                    scan.other_unplayed = true;
                    // Approximated destination-dependent ROPs are *played* by
                    // the parser, so no diagnostic counter records them: the
                    // zero-counter acceptance must not admit them (CR-001).
                    // They are unsupported rendering, not structural damage
                    // (GC-EMF-012 E3).
                    if ROP_APPROXIMATED.contains(&rop) {
                        scan.unsupported = true;
                    }
                }
                _ => {}
            }
            // CR-013 local mitigation: in an EMF+ Only file the pinned
            // parser plays classic drawing records outside GetDC windows
            // (plays_gdi is !dual || gdi), adding content EMF+ playback
            // must not draw. The scan cannot un-draw it, so such a file is
            // unsound for completeness purposes; the proven neutral stub
            // BITBLT is exempt. State/object-creation records are not
            // drawing records and stay unflagged.
            if saw_plus_header && !dual && !gdi_window && CLASSIC_DRAWING_TYPES.contains(&typ) {
                let neutral_stub = matches!(class, Some((_, BlitClass::NeutralStub)));
                if !neutral_stub {
                    scan.sound = false;
                }
            }
        }
        pos = end;
        if pos == bytes.len() {
            reached_end = true;
        }
    }
    if !reached_end {
        scan.sound = false;
    }
    // GC-EMF-012 E2: a continued object still pending at EOF was never
    // installed by the parser (its draw records reference a missing
    // object and lose the image silently) — structural incompleteness.
    if partial.is_some() {
        scan.sound = false;
    }
    scan
}

/// Record-boundary walk for WMF (standard and placeable), mirroring the
/// pinned parser's loop (`wmf::parse`): every record's declared word size
/// must fit the file. The parser stops silently at the first overrun
/// without setting `truncated`, so a malformed tail would otherwise be
/// accepted as a complete prefix (CR-012). Sound when the walk reaches
/// the EOF record (func 0) or ends exactly at the last record boundary;
/// trailing partial bytes, a zero/too-small size, or a record running
/// past the end are unsound. All arithmetic is checked.
fn scan_wmf(bytes: &[u8]) -> bool {
    fn u16le(bytes: &[u8], at: usize) -> Option<u16> {
        let end = at.checked_add(2)?;
        bytes.get(at..end).and_then(|b| b.try_into().ok()).map(u16::from_le_bytes)
    }
    fn u32le(bytes: &[u8], at: usize) -> Option<u32> {
        let end = at.checked_add(4)?;
        bytes.get(at..end).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)
    }
    let placeable = u32le(bytes, 0) == Some(0x9AC6_CDD7);
    let hdr: usize = if placeable { 22 } else { 0 };
    let Some(hsize) = u16le(bytes, hdr.saturating_add(2)).map(usize::from) else { return false };
    if hsize < 9 {
        return false;
    }
    let Some(mut pos) = hdr.checked_add(hsize.saturating_mul(2)) else { return false };
    if pos > bytes.len() {
        return false;
    }
    loop {
        if pos == bytes.len() {
            return true;
        }
        let Some(words) = u32le(bytes, pos).and_then(|w| usize::try_from(w).ok()) else { return false };
        let Some(len) = words.checked_mul(2) else { return false };
        if len < 6 {
            return false;
        }
        let Some(end) = pos.checked_add(len) else { return false };
        if end > bytes.len() {
            return false;
        }
        let func = u16le(bytes, pos.saturating_add(4));
        if func == Some(0) {
            return true;
        }
        pos = end;
    }
}

/// Longest object prefix [`judge_image_carrier`] can need: the innermost
/// image-type field sits at body offset 44 (8 + 32 pattern matrix + 4), so
/// 48 bytes judge every carrier (CR-010).
const OBJECT_PREFIX_MAX: usize = 48;

/// Judges one EMF+ Object record (0x4008) for nested-metafile images, whose
/// losses the parser adds on draw (`add_losses`) from inside the object —
/// invisible to the classic-record walk. `partial` tracks the parser's one
/// continued-object assembly as (id, kind, declared total, assembled
/// length, bounded prefix, judged): chunks accumulate a prefix of at most
/// [`OBJECT_PREFIX_MAX`] bytes and the object is judged once the fields
/// needed are present or the object completes — a first chunk holding
/// only the version no longer condemns a valid split object. A positively
/// nested metafile (image type 2, standalone or in a texture brush) or an
/// unreadable completed object marks the scan unsound.
struct PartialObject {
    id: u16,
    kind: u16,
    total: u32,
    assembled: usize,
    prefix: Vec<u8>,
    judged: bool,
}

fn scan_object(partial: &mut Option<PartialObject>, flags: u16, data: &[u8], sound: &mut bool) {
    fn u32le(bytes: &[u8], at: usize) -> Option<u32> {
        let end = at.checked_add(4)?;
        bytes.get(at..end).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)
    }
    let id = flags & 0xFF;
    let kind = (flags >> 8) & 0x7F;
    let carries_image = kind == 1 || kind == 5;
    if flags & 0x8000 != 0 {
        // Continued object: data starts with the declared total size.
        let Some(total) = u32le(data, 0) else {
            if carries_image {
                *sound = false;
            }
            return;
        };
        let chunk = data.get(4..).unwrap_or(&[]);
        let total_usize = total as usize;
        if partial.as_ref().is_some_and(|p| p.id == id && p.kind == kind && p.total == total) {
            let Some(slot) = partial.as_mut() else { return };
            let room = total_usize.saturating_sub(slot.assembled);
            let take = chunk.len().min(room);
            if !slot.judged && slot.prefix.len() < OBJECT_PREFIX_MAX {
                let want = take.min(OBJECT_PREFIX_MAX - slot.prefix.len());
                slot.prefix.extend_from_slice(&chunk[..want]);
            }
            slot.assembled = slot.assembled.saturating_add(take);
            if carries_image && !slot.judged && (slot.assembled >= OBJECT_PREFIX_MAX || slot.assembled >= total_usize) {
                let prefix = std::mem::take(&mut slot.prefix);
                judge_image_carrier(kind, &prefix, sound);
                slot.judged = true;
            }
            if slot.assembled >= total_usize {
                *partial = None;
            }
            return;
        }
        // First chunk of a new assembly (the parser likewise discards any
        // mismatched partial, silently losing the abandoned object). An
        // abandoned incomplete assembly makes the walk unsound; a fresh
        // assembly still starts after the total field.
        if partial.take().is_some() {
            *sound = false;
        }
        let assembled = chunk.len().min(total_usize);
        let mut prefix: Vec<u8> = chunk[..assembled.min(OBJECT_PREFIX_MAX)].to_vec();
        let mut judged = false;
        if assembled >= total_usize {
            if carries_image {
                judge_image_carrier(kind, &prefix, sound);
            }
            *partial = None;
            return;
        }
        if carries_image && assembled >= OBJECT_PREFIX_MAX {
            judge_image_carrier(kind, &prefix, sound);
            judged = true;
            prefix.clear();
        }
        *partial = Some(PartialObject { id, kind, total, assembled, prefix, judged });
    } else if partial.as_ref().is_some_and(|p| p.id == id && p.kind == kind) {
        // Final piece of a continued object: complete the pending prefix
        // with this record's bytes and judge now. The final piece must supply
        // exactly the declared remaining body; the pinned reader decodes even
        // a short assembly as complete.
        let short_or_long = partial.as_ref().is_some_and(|p| {
            let remaining = (p.total as usize).saturating_sub(p.assembled);
            data.len() != remaining
        });
        if short_or_long {
            *sound = false;
        }
        let slot = partial.take().unwrap_or(PartialObject { id, kind, total: 0, assembled: 0, prefix: Vec::new(), judged: true });
        if carries_image && !slot.judged {
            let room = (slot.total as usize).saturating_sub(slot.assembled);
            let want = data.len().min(room).min(OBJECT_PREFIX_MAX.saturating_sub(slot.prefix.len()));
            let mut prefix = slot.prefix;
            prefix.extend_from_slice(&data[..want]);
            judge_image_carrier(kind, &prefix, sound);
        }
    } else {
        // A final/standalone object that does not match the pending assembly
        // discards it; the pending object is silently lost.
        if partial.take().is_some() {
            *sound = false;
        }
        if carries_image {
            judge_image_carrier(kind, data, sound);
        }
    }
}

/// Checks an assembled EMF+ object body (brush kind 1 or image kind 5) for a
/// nested metafile image (image type 2). Unreadable type fields are unsound:
/// the carrier might be nested and the walk cannot prove otherwise.
fn judge_image_carrier(kind: u16, body: &[u8], sound: &mut bool) {
    fn u32le(bytes: &[u8], at: usize) -> Option<u32> {
        let end = at.checked_add(4)?;
        bytes.get(at..end).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)
    }
    if kind == 5 {
        // Image object: type at 4 (1 = bitmap, 2 = nested metafile).
        match u32le(body, 4) {
            Some(2) => *sound = false,
            Some(_) => {}
            None => *sound = false,
        }
        return;
    }
    // Brush object: version at 0, brush type at 4; type 2 is a texture brush
    // whose image starts after an optional pattern matrix.
    match u32le(body, 4) {
        Some(2) => {
            let with_matrix = u32le(body, 8).is_some_and(|flags| flags & 2 != 0);
            // brush(): data at +8, image at +8 or +32 from there; the image
            // type sits 4 bytes into the image header.
            let image_type_at = if with_matrix { 8 + 32 } else { 8 + 8 } + 4;
            match u32le(body, image_type_at) {
                Some(2) => *sound = false,
                Some(_) => {}
                None => *sound = false,
            }
        }
        Some(_) => {}
        None => *sound = false,
    }
}

fn parse_error(error: craft_metafile::Error) -> MetafileError {
    match error {
        craft_metafile::Error::NotMetafile => MetafileError::UnsupportedFormat,
        craft_metafile::Error::BadHeader => MetafileError::Malformed("bad metafile header".into()),
        craft_metafile::Error::NoRecords => MetafileError::Malformed("no readable records".into()),
        other => MetafileError::Parse(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RenderLimits;

    /// GC-EMF-008-R1 (GC-F010): the pinned parser's actual 8-bit WMF decoding
    /// by LOGFONT charset, over the CP1251 bytes of the recorded Cyrillic
    /// fixture (charset byte at record start + 19). RUSSIAN_CHARSET (204)
    /// decodes as CP1251; OEM_CHARSET (255), DEFAULT_CHARSET (1) and
    /// ANSI_CHARSET (0) all fall through to the parser's CP1252 table — for
    /// OEM that deviates from MS-WMF's META_EXTTEXTOUT table (CP437), and for
    /// DEFAULT it is only right in en-US-like locales. Pinning the deviation
    /// keeps the upstream-blocker classification honest: if a future parser
    /// revision fixes OEM, this test is the tripwire that updates the docs.
    #[test]
    fn wmf_charset_decoding_matches_pinned_parser() {
        const WMF: &[u8] = include_bytes!("../tests/fixtures/text_cyrillic.wmf");
        let texts = |charset: u8| -> Vec<String> {
            let mut bytes = WMF.to_vec();
            // META_CREATEFONTINDIRECT LOGFONT charset byte (verified 204 in
            // the fixture): record start (size words) + 19.
            let at = bytes.windows(2).position(|w| w == [0xFB, 0x02]).expect("createfont record") - 4 + 19;
            assert_eq!(bytes[at], 204);
            bytes[at] = charset;
            let parsed = parse(&bytes, &RenderLimits::DEFAULT).unwrap();
            parsed
                .picture()
                .items
                .iter()
                .filter_map(|item| match item {
                    craft_metafile::Item::Text(t) => Some(t.text.clone()),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(texts(204), ["Привет, мир!", "Диаметр 50"], "RUSSIAN_CHARSET decodes CP1251");
        for cs in [255u8, 1, 0] {
            assert_eq!(texts(cs), ["Ïðèâåò, ìèð!", "Äèàìåòð 50"], "charset {cs} falls through to CP1252");
        }
    }

    // --- GC-EMF-011B package A regression tests (CR-009..CR-013) ---

    fn rec(typ: u32, payload: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&typ.to_le_bytes());
        v.extend_from_slice(&((8 + payload.len()) as u32).to_le_bytes());
        v.extend_from_slice(payload);
        v
    }

    fn emf_file(records: &[Vec<u8>]) -> Vec<u8> {
        let mut v = vec![0u8; 108];
        v[0..4].copy_from_slice(&1u32.to_le_bytes());
        v[4..8].copy_from_slice(&108u32.to_le_bytes());
        v[40..44].copy_from_slice(&0x464D_4520u32.to_le_bytes());
        for r in records {
            v.extend_from_slice(r);
        }
        v.extend_from_slice(&rec(14, &[0u8; 12]));
        v
    }

    fn plus_rec(typ: u16, flags: u16, data: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&typ.to_le_bytes());
        v.extend_from_slice(&flags.to_le_bytes());
        v.extend_from_slice(&((12 + data.len()) as u32).to_le_bytes());
        v.extend_from_slice(&(data.len() as u32).to_le_bytes());
        v.extend_from_slice(data);
        v
    }

    fn comment(payload: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&((4 + payload.len()) as u32).to_le_bytes());
        body.extend_from_slice(&EMF_PLUS_SIGNATURE.to_le_bytes());
        body.extend_from_slice(payload);
        rec(70, &body)
    }

    fn plus_header(dual: bool) -> Vec<u8> {
        plus_rec(0x4001, u16::from(dual), &[0u8; 8])
    }

    #[test]
    fn eof_record_requires_its_body() {
        // CR-009: a bare 8-byte EMR_EOF header is a truncated terminator.
        let full = emf_file(&[]);
        assert!(scan_emfplus(&full).sound, "20-byte EOF terminator is complete");
        let mut truncated = full.clone();
        let at = truncated.len() - 20;
        truncated[at + 4..at + 8].copy_from_slice(&8u32.to_le_bytes());
        truncated.truncate(at + 8);
        assert!(!scan_emfplus(&truncated).sound, "8-byte EOF header must not read as complete");
    }

    #[test]
    fn continued_image_object_is_judged_on_completion() {
        // CR-010: first chunk carries only the 4-byte object version.
        fn run(image_type: u32) -> bool {
            let mut partial = None;
            let mut sound = true;
            let flags = 0x8000 | (5 << 8) | 3; // continued image object id 3
            let mut body = [0u8; 16];
            body[4..8].copy_from_slice(&image_type.to_le_bytes());
            let total = 16u32.to_le_bytes();
            let mut chunk1 = total.to_vec();
            chunk1.extend_from_slice(&body[..4]);
            scan_object(&mut partial, flags, &chunk1, &mut sound);
            let mut chunk2 = total.to_vec();
            chunk2.extend_from_slice(&body[4..]);
            scan_object(&mut partial, flags, &chunk2, &mut sound);
            sound
        }
        assert!(run(1), "split bitmap object completes as a bitmap");
        assert!(!run(2), "split nested-metafile object is caught on completion");
    }

    #[test]
    fn draw_image_points_shear_is_unsupported_not_structural() {
        // CR-011 + GC-EMF-012 E3: axis-aligned placement kept; a sheared
        // placement is well-formed but unsupported (the walk stays sound).
        fn scan_with_flags(points: [(f32, f32); 3], flags: u16, count: u32) -> EmfPlusScan {
            let mut data = vec![0u8; 52];
            data[24..28].copy_from_slice(&count.to_le_bytes());
            for (i, (x, y)) in points.iter().enumerate() {
                let at = 28 + i * 8;
                data[at..at + 4].copy_from_slice(&x.to_le_bytes());
                data[at + 4..at + 8].copy_from_slice(&y.to_le_bytes());
            }
            let mut payload = plus_header(false);
            payload.extend_from_slice(&plus_rec(0x401B, flags, &data));
            scan_emfplus(&emf_file(&[comment(&payload)]))
        }
        let scan_with = |points| scan_with_flags(points, 0, 3);
        let axis = scan_with([(10.0, 10.0), (30.0, 10.0), (10.0, 30.0)]);
        assert!(axis.sound && !axis.unsupported, "axis-aligned placement is exact");
        let sheared = scan_with([(10.0, 10.0), (30.0, 10.0), (20.0, 30.0)]);
        assert!(sheared.sound && sheared.unsupported, "shear is unsupported rendering, not structural damage: {sheared:?}");
        // E flag (0x2000): the pinned parser ignores the serialized effect.
        let effects = scan_with_flags([(10.0, 10.0), (30.0, 10.0), (10.0, 30.0)], 0x2000, 3);
        assert!(effects.sound && effects.unsupported, "effect-bearing placement is unsupported rendering: {effects:?}");
        // Count must be exactly 3; the parser reads three points regardless.
        let bad_count = scan_with_flags([(10.0, 10.0), (30.0, 10.0), (10.0, 30.0)], 0, 2);
        assert!(!bad_count.sound, "declared Count != 3 is a malformed record: {bad_count:?}");
    }

    fn split_bitmap_payload(total: u32, first_len: usize, second_len: usize) -> Vec<u8> {
        let mut body = [0u8; 44];
        body[4..8].copy_from_slice(&1u32.to_le_bytes()); // bitmap image object
        let mut payload = plus_header(false);
        let cont = 0x8000 | (5 << 8) | 3;
        let mut chunk1 = total.to_le_bytes().to_vec();
        chunk1.extend_from_slice(&body[..first_len]);
        payload.extend_from_slice(&plus_rec(0x4008, cont, &chunk1));
        payload.extend_from_slice(&plus_rec(0x4008, (5 << 8) | 3, &body[first_len..first_len + second_len]));
        payload
    }

    #[test]
    fn draw_image_before_pending_image_completion_is_unsound() {
        let mut body = [0u8; 16];
        body[4..8].copy_from_slice(&1u32.to_le_bytes()); // bitmap image object
        let cont = 0x8000 | (5 << 8) | 3;
        let mut chunk1 = 16u32.to_le_bytes().to_vec();
        chunk1.extend_from_slice(&body[..4]);
        let draw = vec![0u8; 40];
        let mut pending = plus_header(false);
        pending.extend_from_slice(&plus_rec(0x4008, cont, &chunk1));
        pending.extend_from_slice(&plus_rec(0x401A, 3, &draw));
        assert!(!scan_emfplus(&emf_file(&[comment(&pending)])).sound, "draw before the image object completes is rejected");
        let mut completed = plus_header(false);
        completed.extend_from_slice(&plus_rec(0x4008, cont, &chunk1));
        completed.extend_from_slice(&plus_rec(0x4008, (5 << 8) | 3, &body[4..]));
        completed.extend_from_slice(&plus_rec(0x401A, 3, &draw));
        assert!(scan_emfplus(&emf_file(&[comment(&completed)])).sound, "same draw after completion is accepted");
    }

    #[test]
    fn emfplus_header_must_follow_the_emf_header() {
        let rect = rec(43, &[0u8; 16]);
        let late_header = emf_file(&[rect.clone(), comment(&plus_header(false))]);
        assert!(!scan_emfplus(&late_header).sound, "EMF+ header after classic drawing is rejected");
        let early_header = emf_file(&[comment(&plus_header(false))]);
        assert!(scan_emfplus(&early_header).sound, "header immediately after the EMF header is accepted");
        let classic_only = emf_file(&[rect]);
        assert!(scan_emfplus(&classic_only).sound, "classic-only files keep their behavior");
    }

    #[test]
    fn abandoned_continued_image_is_unsound() {
        let mut body = [0u8; 16];
        body[4..8].copy_from_slice(&1u32.to_le_bytes());
        let cont = 0x8000 | (5 << 8) | 3;
        let mut chunk1 = 16u32.to_le_bytes().to_vec();
        chunk1.extend_from_slice(&body[..4]);
        let unrelated = plus_rec(0x4008, (1 << 8) | 4, &[0u8; 12]);
        let mut payload = plus_header(false);
        payload.extend_from_slice(&plus_rec(0x4008, cont, &chunk1));
        payload.extend_from_slice(&unrelated);
        assert!(!scan_emfplus(&emf_file(&[comment(&payload)])).sound, "abandoned continuation is unsound");
        let mut cleared = plus_header(false);
        cleared.extend_from_slice(&plus_rec(0x4008, cont, &chunk1));
        cleared.extend_from_slice(&plus_rec(0x4008, (5 << 8) | 4, &[0u8; 16]));
        assert!(!scan_emfplus(&emf_file(&[comment(&cleared)])).sound, "cleared continuation is unsound");
    }

    #[test]
    fn final_piece_length_matches_declared_total() {
        let exact = split_bitmap_payload(44, 20, 24);
        assert!(scan_emfplus(&emf_file(&[comment(&exact)])).sound, "44-byte split into 20 and 24 is complete");
        let short = split_bitmap_payload(48, 20, 24);
        assert!(!scan_emfplus(&emf_file(&[comment(&short)])).sound, "declared 48 with 44 assembled is unsound");
    }

    #[test]
    fn emfplus_only_classic_drawing_is_unsound() {
        // CR-013 mitigation: classic drawing outside GetDC in an EMF+ Only
        // file (dual=false after a seen EMF+ header) cannot be trusted;
        // dual fallback (skipped) and plain EMF are unaffected.
        let rect = rec(43, &[0u8; 16]);
        let only = emf_file(&[comment(&plus_header(false)), rect.clone()]);
        assert!(!scan_emfplus(&only).sound, "extra classic rectangle in an EMF+ Only file");
        let dual = emf_file(&[comment(&plus_header(true)), rect.clone()]);
        assert!(scan_emfplus(&dual).sound, "skipped dual fallback is not played");
        let plain = emf_file(&[rect]);
        assert!(scan_emfplus(&plain).sound, "plain EMF classic drawing is the picture");
        // GC-EMF-012 E1: LINETO (emits via line_chain) and ARC (47) are
        // drawing records too — a MOVETOEX+LINETO or ARC outside GetDC in
        // an EMF+ Only file is extra classic drawing.
        for typ in [47u32, 54] {
            let draw = rec(typ, &[0u8; 16]);
            let file = emf_file(&[comment(&plus_header(false)), draw]);
            assert!(!scan_emfplus(&file).sound, "classic record {typ} in an EMF+ Only file is extra drawing");
            let dual_file = emf_file(&[comment(&plus_header(true)), rec(typ, &[0u8; 16])]);
            assert!(scan_emfplus(&dual_file).sound, "skipped dual fallback record {typ} stays sound");
        }
    }

    /// GC-EMF-012 E2: a continued image object whose final chunk never
    /// arrives is structural incompleteness at EOF; the same object
    /// completed by a second chunk is sound.
    #[test]
    fn unfinished_continued_object_at_eof_is_unsound() {
        let cont = 0x8000 | (5 << 8) | 3;
        let mut chunk1 = 16u32.to_le_bytes().to_vec();
        chunk1.extend_from_slice(&[0u8; 4]); // version only
        let mut payload = plus_header(false);
        payload.extend_from_slice(&plus_rec(0x4008, cont, &chunk1));
        let incomplete = emf_file(&[comment(&payload)]);
        assert!(!scan_emfplus(&incomplete).sound, "pending continuation at EOF is structural incompleteness");
        let mut chunk2 = 16u32.to_le_bytes().to_vec();
        chunk2.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // bitmap type 1 + rest
        payload.extend_from_slice(&plus_rec(0x4008, cont, &chunk2));
        let complete = emf_file(&[comment(&payload)]);
        assert!(scan_emfplus(&complete).sound, "completed split object stays sound");
    }

    #[test]
    fn wmf_walk_rejects_truncated_records() {
        // CR-012: standard WMF header (9 words) + records.
        fn wmf(records: &[u8]) -> Vec<u8> {
            let mut v = vec![0u8; 18];
            v[0..2].copy_from_slice(&1u16.to_le_bytes());
            v[2..4].copy_from_slice(&9u16.to_le_bytes());
            v[4..6].copy_from_slice(&0x0100u16.to_le_bytes());
            v.extend_from_slice(records);
            v
        }
        let eof = [3, 0, 0, 0, 0, 0];
        assert!(scan_wmf(&wmf(&eof)), "EOF-terminated standard WMF");
        let exact_end = [4, 0, 0, 0, 0x03, 0x01, 0, 0];
        assert!(scan_wmf(&wmf(&exact_end)), "walk ending at the last record boundary");
        let overrun = [100, 0, 0, 0, 0x03, 0x01];
        assert!(!scan_wmf(&wmf(&overrun)), "record size past EOF is truncated, not a complete prefix");
        let partial_tail = [1, 0];
        assert!(!scan_wmf(&wmf(&partial_tail)), "trailing partial size field");
        // Placeable: 22-byte header, record header size at offset 20.
        let mut placeable = vec![0u8; 40];
        placeable[0..4].copy_from_slice(&0x9AC6_CDD7u32.to_le_bytes());
        placeable[24..26].copy_from_slice(&9u16.to_le_bytes());
        placeable.extend_from_slice(&eof);
        assert!(scan_wmf(&placeable), "EOF-terminated placeable WMF");
        let mut placeable_bad = placeable.clone();
        placeable_bad.truncate(placeable_bad.len() - 3);
        assert!(!scan_wmf(&placeable_bad), "placeable WMF truncated mid-record");
    }
}
