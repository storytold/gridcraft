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
    /// docs in this type). Always true for WMF, where the scan does not run.
    pub fn emfplus_scan_sound(&self) -> bool {
        self.emfplus_scan_sound
    }

    /// Whether a played classic blit carried a non-neutral ROP the parser
    /// counts as unplayed. Blocks the stub exemption regardless of counts.
    pub fn emfplus_other_unplayed(&self) -> bool {
        self.emfplus_other_unplayed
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
            && self.has_emfplus
            && self.emfplus_stub_bitblts > 0
            && d.unplayed_raster_ops as usize == self.emfplus_stub_bitblts
            && d.skipped_records == 0
            && !d.truncated
            && d.dropped_images == 0
            && d.ignored_clips == 0;
        // For EMF the parser stops at the first malformed record size without
        // a diagnostic; a structurally unsound walk therefore refuses even
        // when every counter happens to read zero.
        let walk_sound = self.format != MetafileFormat::Emf || self.emfplus_scan_sound;
        if (d.is_complete() && walk_sound) || emfplus_stub { Ok(()) } else { Err(MetafileError::Incomplete(self.diagnostics)) }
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
        EmfPlusScan { has_emfplus: false, played_stubs: 0, sound: true, other_unplayed: false }
    };
    Ok(ParsedMetafile {
        format,
        picture,
        diagnostics,
        has_emfplus: scan.has_emfplus,
        emfplus_stub_bitblts: scan.played_stubs,
        emfplus_scan_sound: scan.sound,
        emfplus_other_unplayed: scan.other_unplayed,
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
}

/// The neutral stub ROP: ternary index 0xAA is the Boolean operation "D"
/// (destination unchanged) for every source/pattern bit (MS-RDPEGDI
/// ROP3_OPERATION_INDEX), so a played record carrying it changes nothing
/// whatever bitmap it names — the source fields need no checking.
const ROP_NEUTRAL_D: u32 = 0x00AA_0029;
/// Source-less ROPs the parser plays as fills (PATCOPY, BLACKNESS, WHITENESS).
const ROP_PLAYED_FILLS: [u32; 3] = [0x00F0_0021, 0x0000_0042, 0x00FF_0062];
/// Source ROPs the parser plays exactly (SRCCOPY, SRCAND, SRCPAINT, SRCINVERT).
const ROP_PLAYED_COPIES: [u32; 4] = [0x00CC_0020, 0x0088_00C6, 0x00EE_0086, 0x0066_0046];
/// "EMF+" identifier in a GDICOMMENT record.
const EMF_PLUS_SIGNATURE: u32 = 0x2B46_4D45;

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
    let unsound = EmfPlusScan { has_emfplus: false, played_stubs: 0, sound: false, other_unplayed: false };
    let Some(header) = u32le(bytes, 4).and_then(to_usize) else { return unsound };
    let mut pos = header.max(88);
    if pos > bytes.len() {
        return unsound;
    }
    let mut scan = EmfPlusScan { has_emfplus: false, played_stubs: 0, sound: true, other_unplayed: false };
    let mut dual = false;
    let mut gdi_window = false;
    // The one continued EMF+ object the parser assembles at a time:
    // (object id, kind, declared total bytes).
    let mut partial: Option<(u16, u16, u32, usize)> = None;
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
                    0x4001 => dual = pflags & 1 != 0,
                    0x4004 => gdi_window = true,
                    0x4008 => {
                        scan_object(&mut partial, pflags, pdata, &mut scan.sound);
                    }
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
            let classify_at = |rop_at: usize, bits_at: usize| -> Option<BlitClass> {
                let rop = u32le(record, rop_at)?;
                match classify_rop(rop) {
                    BlitClass::OtherLoss if rop_uses_source(rop) && !u32le(record, bits_at).is_some_and(|n| n > 0) => None,
                    class => Some(class),
                }
            };
            let class = match typ {
                76 | 77 if size >= 44 => classify_at(40, 96),
                81 if size >= 72 => classify_at(68, 60),
                _ => None,
            };
            match class {
                Some(BlitClass::NeutralStub) => scan.played_stubs = scan.played_stubs.saturating_add(1),
                Some(BlitClass::OtherLoss) => scan.other_unplayed = true,
                _ => {}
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
    scan
}

/// Judges one EMF+ Object record (0x4008) for nested-metafile images, whose
/// losses the parser adds on draw (`add_losses`) from inside the object —
/// invisible to the classic-record walk. `partial` tracks the parser's one
/// continued-object assembly: only a first chunk (or a standalone object)
/// carries the image-type fields; middle chunks were judged at assembly
/// start. A positively nested metafile (image type 2, standalone or in a
/// texture brush) or an unreadable first chunk marks the scan unsound.
fn scan_object(partial: &mut Option<(u16, u16, u32, usize)>, flags: u16, data: &[u8], sound: &mut bool) {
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
        if partial.is_some_and(|(pid, pkind, ptotal, _)| (pid, pkind, ptotal) == (id, kind, total)) {
            // Middle chunk: the type was judged at assembly start. Track
            // the assembled length so completion clears the slot like the
            // parser does.
            if let Some((_, _, _, len)) = partial {
                let assembled = len.saturating_add(data.len().saturating_sub(4));
                if assembled >= total as usize {
                    *partial = None;
                } else if let Some(slot) = partial {
                    slot.3 = assembled;
                }
            }
            return;
        }
        let assembled = data.len().saturating_sub(4);
        *partial = (assembled < total as usize).then_some((id, kind, total, assembled));
        if carries_image {
            // Assembled object data starts after the total field.
            judge_image_carrier(kind, &data[4.min(data.len())..], sound);
        }
    } else {
        let is_final_piece = partial.is_some_and(|(pid, pkind, _, _)| pid == id && pkind == kind);
        *partial = None;
        if !is_final_piece && carries_image {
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
}
