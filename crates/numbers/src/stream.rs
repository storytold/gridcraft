//! The IWA layer: chunk framing, the field walker, and the object stream.
//!
//! Each `.iwa` part is a sequence of chunks: a `00` tag byte, a 24-bit
//! little-endian payload length, then a raw Snappy block. The decompressed
//! stream is a run of objects: an `ArchiveInfo` envelope holding the object
//! identifier and one or more `MessageInfo { type, version, length }`
//! entries, with each entry's payload following as raw bytes, in order.
//!
//! Field tags inside the envelopes use the standard varint wire encoding, so
//! a small generic walker reads them. The envelope grammar is walked
//! strictly: a repeated field, a field with the wrong wire type, or a
//! truncated value breaks the framing — fields the grammar does not name at
//! all are skipped, but nothing named is silently dropped or overwritten.
//! Absent optional fields stay normal: a `MessageInfo` may omit its version,
//! and an `ArchiveInfo` may carry no `MessageInfo` at all.

use crate::container::Package;
use crate::error::{Error, FormatError};
use crate::snappy;

/// One decoded object message: one `MessageInfo` and the payload it sized.
/// The version bytes ride along for the types whose grammar this reader
/// trusts; `read.rs` refuses an unmeasured version of those.
pub(crate) struct Object {
    pub(crate) identifier: u64,
    pub(crate) type_number: u64,
    pub(crate) version: Option<Vec<u8>>,
    pub(crate) payload: Vec<u8>,
}

/// A `(field number, value)` pair from one message. This format's framing uses
/// varints and length-delimited fields only; a fixed-width field is walked
/// past and recorded without its bytes, because nothing in the proven grammar
/// reads one.
pub(crate) enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed,
    Fixed4,
}

impl Field<'_> {
    /// The wire type's name, as a refusal that cites a field states it.
    pub(crate) fn wire_name(&self) -> &'static str {
        match self {
            Field::Varint(_) => "varint",
            Field::Bytes(_) => "length-delimited",
            Field::Fixed => "fixed-64",
            Field::Fixed4 => "fixed-32",
        }
    }
}

/// What keeping one walked object really costs beyond its payload bytes:
/// the `Object` struct (64 bytes) plus the allocator headers of its payload
/// and version allocations. Charged with every retained copy, so kept
/// memory cannot run ahead of the package budget — measured before this
/// rule: one `Object` per envelope grew 764 MiB from a 68.7 MiB package,
/// and the `Vec<Object>` growth overflowed `Vec` capacity on wasm32.
pub(crate) const WALKED_RETENTION_OVERHEAD: usize = 128;

/// The object types whose payloads this reader walks: tables, tiles and
/// data lists. Every other type's payload is left where it lies, so a
/// package full of stylesheets costs its framing, never a second copy.
pub(crate) const WALKED_TYPES: [u64; 3] = [6001, 6002, 6005];

/// What one collected `MessageInfo` entry costs the temporary vector: the
/// tuple, its slot in the growing vector and their headers. The entry no
/// longer owns a version copy — the version is borrowed from the stream
/// until the retention charge buys a copy — so the length this joins with
/// at the declaration is charged as DECLARED content, on purpose: a
/// declaration storm pays for the bytes it states before the walk knows
/// which objects it will retain. Walked objects pay again for the real
/// copy at retention; the double payment for those is the honest price of
/// refusing storms before they allocate.
const MESSAGE_INFO_TEMPORARY_OVERHEAD: usize = 64;

/// Walks the fields of one message body LAZILY: each `next` parses exactly
/// one field and yields `Err` naming the message once, when a walk breaks.
/// Nothing here collects: a message of many small wire fields costs its
/// iterator, not a vector sized by sixteen bytes of heap per input byte.
pub(crate) struct Fields<'a> {
    rest: &'a [u8],
    why: &'static str,
    done: bool,
}

pub(crate) fn fields<'a>(body: &'a [u8], why: &'static str) -> Fields<'a> {
    Fields { rest: body, why, done: false }
}

impl<'a> Iterator for Fields<'a> {
    type Item = Result<(u64, Field<'a>), String>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        if self.rest.is_empty() {
            self.done = true;
            return None;
        }
        match walk_field(&mut self.rest, self.why) {
            Ok(item) => Some(Ok(item)),
            Err(detail) => {
                self.done = true;
                Some(Err(detail))
            }
        }
    }
}

/// Parses the field at the front of `rest`, advancing it exactly past what
/// this field's wire type consumed.
fn walk_field<'a>(rest: &mut &'a [u8], why: &str) -> Result<(u64, Field<'a>), String> {
    let body = *rest;
    let (key, after_key) = varint(body, 0).ok_or_else(|| format!("{why}: truncated field key"))?;
    let (number, wire) = (key >> 3, key & 0x07);
    if number == 0 {
        return Err(format!("{why}: field number zero"));
    }
    let (field, end) = match wire {
        0 => {
            let (v, after_value) = varint(body, after_key).ok_or_else(|| format!("{why}: truncated varint in field {number}"))?;
            (Field::Varint(v), after_value)
        }
        1 => {
            let after_value = after_key.checked_add(8).ok_or_else(|| format!("{why}: fixed-64 length overflow"))?;
            if after_value > body.len() {
                return Err(format!("{why}: fixed-64 field {number} runs past the message"));
            }
            (Field::Fixed, after_value)
        }
        2 => {
            let (len, after_len) = varint(body, after_key).ok_or_else(|| format!("{why}: truncated length in field {number}"))?;
            let len = usize::try_from(len).map_err(|_| format!("{why}: field {number} length overflows"))?;
            let after_value = after_len.checked_add(len).ok_or_else(|| format!("{why}: field {number} length overflows"))?;
            if after_value > body.len() {
                return Err(format!("{why}: field {number} runs past the message"));
            }
            (Field::Bytes(&body[after_len..after_value]), after_value)
        }
        5 => {
            let after_value = after_key.checked_add(4).ok_or_else(|| format!("{why}: fixed-32 length overflow"))?;
            if after_value > body.len() {
                return Err(format!("{why}: fixed-32 field {number} runs past the message"));
            }
            (Field::Fixed4, after_value)
        }
        // Wire types 3 and 4 are group encoding, which no observed
        // object uses; treat one as a framing break.
        other => return Err(format!("{why}: wire type {other} in field {number}")),
    };
    *rest = &body[end..];
    Ok((number, field))
}

/// Set-once capture for a varint field: the first occurrence sets it, a
/// repeat stating the same value is the same fact twice and passes, and a
/// repeat stating a different value refuses naming both. No field of the
/// trusted grammar is ever last-wins — a row that declares version 7 then
/// version 5 is two truths about one record, not a correction.
pub(crate) fn set_once_u64(slot: &mut Option<u64>, value: u64, field: u64) -> Result<(), String> {
    match *slot {
        None => *slot = Some(value),
        Some(seen) if seen == value => {}
        Some(seen) => return Err(format!("field {field} is declared twice with different values: {seen} then {value}")),
    };
    Ok(())
}

/// Set-once capture for a length-delimited field; a differing repeat names
/// both lengths rather than the bytes, which can be megabytes long.
pub(crate) fn set_once_bytes<'a>(slot: &mut Option<&'a [u8]>, value: &'a [u8], field: u64) -> Result<(), String> {
    match *slot {
        None => *slot = Some(value),
        Some(seen) if seen == value => {}
        Some(seen) => {
            return Err(format!("field {field} is declared twice with different payloads ({} bytes then {} bytes)", seen.len(), value.len()));
        }
    };
    Ok(())
}

/// Reads a varint at `pos`, returning `(value, next position)`. A varint
/// longer than ten bytes, or a tenth byte whose payload exceeds the one bit a
/// `u64` still has at shift 63, is refused: the alternative reads an over-long
/// encoding as a small value, and a whole object can hide behind that zero.
pub(crate) fn varint(data: &[u8], pos: usize) -> Option<(u64, usize)> {
    let mut value: u64 = 0;
    let mut shift = 0u32;
    let mut pos = pos;
    loop {
        let byte = *data.get(pos)?;
        pos += 1;
        let payload = u64::from(byte & 0x7f);
        if shift >= 64 || (shift == 63 && payload > 1) {
            return None;
        }
        value |= payload << shift;
        if byte & 0x80 == 0 {
            return Some((value, pos));
        }
        shift = shift.checked_add(7)?;
    }
}

/// The object type numbers the specification names, kept so callers can read
/// the wiring beside the names.
pub(crate) const TYPE_TABLE: u64 = 6001;
pub(crate) const TYPE_TILE: u64 = 6002;
pub(crate) const TYPE_DATA_LIST: u64 = 6005;

/// The versions measured on our own documents for the three trusted types —
/// all of them, from a census of the whole fixture corpus (43 + 1 table
/// objects, 100 tiles, 1,055 data lists). A trusted object whose version is
/// present but not listed here is an object of a grammar this reader has
/// never seen; it refuses. This function judges a declared version only;
/// the requirement that a walked object declare one at all is enforced one
/// level up by `read.rs::check_version`, whose `VersionMissing` guard
/// refuses an absent version on types 6001, 6002 and 6005.
pub(crate) fn version_measured(object: u64, version: &[u8]) -> bool {
    let measured: &[&[u8]] = match object {
        TYPE_TABLE => &TABLE_VERSIONS,
        TYPE_TILE => &TILE_VERSIONS,
        TYPE_DATA_LIST => &DATA_LIST_VERSIONS,
        _ => return true,
    };
    measured.contains(&version)
}

/// Table objects (6001): the form in the other forty-three table objects,
/// and the reordered bytes `0a 00 03` measured once, on WIDE_256col.
const TABLE_VERSIONS: [&[u8]; 2] = [&[0x03, 0x02, 0x0a], &[0x0a, 0x00, 0x03]];
const TILE_VERSIONS: [&[u8]; 1] = [&[0x01, 0x00, 0x05]];
const DATA_LIST_VERSIONS: [&[u8]; 2] = [&[0x01, 0x00, 0x05], &[0x03, 0x02, 0x0a]];

/// Decompresses every chunk of one `.iwa` part, concatenated, charging the
/// decompressed bytes against the package budget.
pub(crate) fn part_stream(package: &mut Package, part: &str, bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    // Track what the allocator has committed for `out`, so the budget
    // charges the reserved capacity — the real resident bytes — rather
    // than only the length it holds. Growth doubles reserve capacity, and
    // length-only charging let the peak run up to twice the charge ahead.
    let mut charged_capacity = 0usize;
    let mut pos = 0;
    while pos < bytes.len() {
        let tag = *bytes.get(pos).ok_or(FormatError::EntryTruncated { want: pos + 1, have: bytes.len() })?;
        if tag != 0 {
            return Err(FormatError::ChunkTag { part: part.to_string(), tag }.into());
        }
        let len_at = bytes.get(pos + 1..pos + 4).ok_or(FormatError::EntryTruncated { want: pos + 4, have: bytes.len() })?;
        let len = usize::from(len_at[0]) | (usize::from(len_at[1]) << 8) | (usize::from(len_at[2]) << 16);
        let block_start = pos + 4;
        let block_end = block_start.checked_add(len).ok_or(FormatError::EntryTruncated { want: usize::MAX, have: bytes.len() })?;
        let block = bytes.get(block_start..block_end).ok_or(FormatError::EntryTruncated { want: block_end, have: bytes.len() })?;
        // `snappy::decode` was told the chunk's start offset, so its errors
        // already point at the chunk inside the part; name the part too.
        let decoded = snappy::decode(block, pos).map_err(|e| match e {
            FormatError::Snappy { offset, detail } => FormatError::Snappy { offset, detail: format!("{detail} (in {part})") },
            other => other,
        })?;
        // snappy::decode enforces the 65,536-byte chunk ceiling, which the
        // specification states as a property of every chunk; a declaration
        // past it is the proven refusal.
        // The decoded block itself is a temporary bounded by the chunk
        // ceiling and freed every pass; what stays is `out`'s capacity.
        // The growth is PLANNED, CHARGED and only then allocated: a part
        // whose decoded stream crosses the budget must be refused before
        // the allocator ever reserves the oversized buffer, so the peak
        // stays inside what the budget allows instead of running one
        // doubling ahead of the refusal.
        let needed = out.len() + decoded.len();
        if needed > out.capacity() {
            let planned = (out.capacity() * 2).max(needed).max(1024);
            package.charge((planned - charged_capacity) as u64)?;
            charged_capacity = planned;
            out.reserve_exact(planned - out.len());
        }
        out.extend_from_slice(&decoded);
        // Insurance only: `reserve_exact` normally delivers exactly the
        // planned capacity, so this delta is zero. If the allocator ever
        // commits more than planned, the budget hears about it.
        let capacity = out.capacity();
        if capacity > charged_capacity {
            package.charge((capacity - charged_capacity) as u64)?;
            charged_capacity = capacity;
        }
        pos = block_end;
    }
    Ok(out)
}

/// Walks every `.iwa` part and decodes its object stream.
///
/// No uniqueness holds across (identifier, type, version) in the general
/// case — our own ViewState dumps hold the same key three times with
/// different payloads, housekeeping records of the save process. The reader
/// therefore assigns no meaning to the key here; the types a cell path
/// depends on (tables, tiles, data lists) get their contradiction and version
/// gates where they are indexed, in `read.rs`.
pub(crate) fn read_objects(package: &mut Package) -> Result<(Vec<Object>, bool), Error> {
    let mut objects = Vec::new();
    let mut saw_object = false;
    for (name, bytes) in package.take_iwa_parts() {
        let stream = part_stream(package, &name, &bytes)?;
        parse_objects(&name, &stream, &mut objects, &mut saw_object, &mut |used| package.charge(used as u64))?;
    }
    Ok((objects, saw_object))
}

/// Decodes one decompressed object stream into `out`. `charge` accounts
/// every retained payload copy to the caller's budget; tests that hold no
/// package pass a closure that never refuses.
fn parse_objects(
    part: &str,
    stream: &[u8],
    out: &mut Vec<Object>,
    saw_object: &mut bool,
    charge: &mut dyn FnMut(usize) -> Result<(), Error>,
) -> Result<(), Error> {
    let broken = |offset: usize, detail: String| Error::from(FormatError::Framing { offset, detail });
    let mut pos = 0;
    while pos < stream.len() {
        let (envelope_len, body_at) = varint(stream, pos).ok_or_else(|| broken(pos, "truncated envelope length".to_string()))?;
        let envelope_len = usize::try_from(envelope_len).map_err(|_| broken(pos, "envelope length overflows".to_string()))?;
        let envelope_end = body_at.checked_add(envelope_len).ok_or_else(|| broken(pos, "envelope length overflows".to_string()))?;
        let envelope = stream.get(body_at..envelope_end).ok_or_else(|| broken(pos, "envelope runs off the stream".to_string()))?;

        let mut identifier: Option<u64> = None;
        // The version is held BORROWED from the decompressed stream: it can
        // run the length of the part, and a copy made at declaration would be
        // allocated before the charge below pays for it. Only the retention
        // charge, below, buys a copy — of the objects this reader keeps.
        let mut infos: Vec<(u64, Option<&[u8]>, usize)> = Vec::new();
        for item in fields(envelope, "ArchiveInfo") {
            let (number, value) = item.map_err(|why| broken(pos, why))?;
            match (number, &value) {
                (1, Field::Varint(v)) => {
                    if identifier.is_some() {
                        return Err(broken(pos, "ArchiveInfo repeats its identifier".to_string()));
                    }
                    identifier = Some(*v);
                }
                (1, _) => return Err(broken(pos, "ArchiveInfo carries its identifier with the wrong wire type".to_string())),
                (2, Field::Bytes(mi)) => {
                    let mut type_number = None;
                    let mut version: Option<&[u8]> = None;
                    let mut length = None;
                    for item in fields(mi, "MessageInfo") {
                        let (g, v) = item.map_err(|why| broken(pos, why))?;
                        match (g, &v) {
                            (1, Field::Varint(v)) => {
                                if type_number.is_some() {
                                    return Err(broken(pos, "MessageInfo repeats its type".to_string()));
                                }
                                type_number = Some(*v);
                            }
                            (2, Field::Bytes(v)) => {
                                if version.is_some() {
                                    return Err(broken(pos, "MessageInfo repeats its version".to_string()));
                                }
                                version = Some(*v);
                            }
                            (3, Field::Varint(v)) => {
                                if length.is_some() {
                                    return Err(broken(pos, "MessageInfo repeats its length".to_string()));
                                }
                                length = Some(*v);
                            }
                            // Fields 4 and up carry housekeeping references;
                            // the reader keeps no meaning for them.
                            (g, _) if g > 3 => {}
                            (g, _) => return Err(broken(pos, format!("MessageInfo carries field {g} with the wrong wire type"))),
                        }
                    }
                    let (Some(type_number), Some(length)) = (type_number, length) else {
                        return Err(broken(pos, format!("MessageInfo in {part} lacks its type or length")));
                    };
                    let length = usize::try_from(length).map_err(|_| broken(pos, "message length overflows".to_string()))?;
                    // The envelope walk collects one temporary entry per
                    // declaration, and a single `ArchiveInfo` may repeat
                    // six stored bytes millions of times. The entry — its
                    // tuple, its vector slot and the growth slack — is
                    // charged as it arrives, together with the length of
                    // the version the entry names (declared content,
                    // borrowed, not yet copied: see
                    // MESSAGE_INFO_TEMPORARY_OVERHEAD), so the temporary
                    // can never outrun the budget that pays for it. The
                    // charge is not refunded: the same budget that limits
                    // retention limits declaration storms.
                    charge(MESSAGE_INFO_TEMPORARY_OVERHEAD + version.as_ref().map_or(0, |held| held.len()))?;
                    infos.push((type_number, version, length));
                }
                (2, _) => return Err(broken(pos, "ArchiveInfo carries a MessageInfo with the wrong wire type".to_string())),
                // Unknown envelope fields are skipped, as the specification's
                // object-level walk skips them.
                _ => {}
            }
        }
        if infos.is_empty() {
            // An envelope with no messages is housekeeping; it needs no
            // identifier because it owns no payload.
            pos = envelope_end;
            continue;
        }
        let identifier = identifier.ok_or_else(|| broken(pos, "ArchiveInfo owns payloads but lacks its identifier".to_string()))?;

        // Payloads follow the envelope, raw, one per MessageInfo in order.
        let mut at = envelope_end;
        for (type_number, version, length) in infos {
            let end = at.checked_add(length).ok_or_else(|| broken(at, "payload length overflows".to_string()))?;
            let payload_bytes =
                stream.get(at..end).ok_or_else(|| broken(at, format!("payload of object {identifier} type {type_number} runs off the stream")))?;
            // An envelope's MessageInfo states one object of the index;
            // seeing any of them is the whole evidence the empty-index
            // guard needs, so that check no longer makes retention of
            // every type necessary.
            *saw_object = true;
            // Retention rule: only the types this reader walks (§1: tables,
            // tiles, data lists) are kept at all — the `Object` slot and
            // its version vector cost real bytes, and a package of
            // millions of housekeeping envelopes must cost nothing beyond
            // its own bytes. The retained copy is charged to the package
            // budget with a fixed per-object overhead: the struct, its two
            // allocations and their headers, so the kept memory stays
            // within a small factor of the charged bytes. Every other
            // object leaves no trace in memory.
            // The temporary entry this loop already consumed charged its
            // way in (see the `infos` walk above); only the retained copy
            // is charged again here, for the types the reader keeps.
            if WALKED_TYPES.contains(&type_number) {
                // The version vector is retained beside the payload, so it
                // is charged with the same care as both.
                charge(payload_bytes.len() + version.as_ref().map_or(0, |held| held.len()) + WALKED_RETENTION_OVERHEAD)?;
                out.push(Object { identifier, type_number, version: version.map(<[u8]>::to_vec), payload: payload_bytes.to_vec() });
            }
            at = end;
        }
        pos = at;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Guard;

    #[test]
    fn varints_stop_at_the_u64_width() {
        // The nine `80` bytes then `02`: a tenth payload group at shift 63
        // where only one bit fits. The old reader shifted first and tested
        // after, reading this as zero.
        let over = [0x80u8, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x02];
        assert_eq!(varint(&over, 0), None);
        // The same prefix ending in `01` is the legal encoding of 2^63.
        let legal = [0x80u8, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01];
        assert_eq!(varint(&legal, 0), Some((1u64 << 63, 10)));
        // Ordinary values still read.
        assert_eq!(varint(&[0xac, 0x02], 0), Some((300, 2)));
    }

    #[test]
    fn strict_envelopes_accept_measured_shapes_and_refuse_lies() {
        // ArchiveInfo{ id=7, MessageInfo{type=6002, version=01 00 05, len=2} }
        // + payload `ab`, one measured object.
        let mi: Vec<u8> = [0x08, 0xf2, 0x2e, 0x12, 3, 0x01, 0x00, 0x05, 0x18, 0x02].into();
        let mut env: Vec<u8> = vec![0x08, 0x07, 0x12, mi.len() as u8];
        env.extend_from_slice(&mi);
        let mut stream: Vec<u8> = vec![env.len() as u8];
        stream.extend_from_slice(&env);
        stream.extend_from_slice(b"ab");
        let mut out = Vec::new();
        let mut saw = false;
        parse_objects("t.iwa", &stream, &mut out, &mut saw, &mut |_| Ok(())).expect("the measured shape parses");
        assert!(saw, "a walked object is the evidence the empty-index guard needs");
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].identifier, out[0].type_number, out[0].payload.as_slice()), (7, 6002, &b"ab"[..]));
        assert_eq!(out[0].version.as_deref(), Some(&[0x01, 0x00, 0x05][..]));

        // The same envelope with the MessageInfo's type repeated inside a
        // second copy… and with the type field's wire type swapped to bytes:
        // both are framing breaks, not silent drops.
        let wrong_wire: Vec<u8> = [0x0a, 0x02, 0xf2, 0x2e, 0x12, 3, 0x01, 0x00, 0x05, 0x18, 0x02].into();
        let mut env2: Vec<u8> = vec![0x08, 0x07, 0x12, wrong_wire.len() as u8];
        env2.extend_from_slice(&wrong_wire);
        let mut stream2: Vec<u8> = vec![env2.len() as u8];
        stream2.extend_from_slice(&env2);
        assert!(
            parse_objects("t.iwa", &stream2, &mut Vec::new(), &mut false, &mut |_| Ok(())).is_err(),
            "a wrong wire type on MessageInfo.type must break framing"
        );
    }

    #[test]
    fn message_info_declarations_pay_their_way_as_they_arrive() {
        // The reviewer's attack in miniature: one `ArchiveInfo` repeating
        // `12 04 08 01 18 00` declares thousands of zero-payload objects of
        // unwalked type 1. Nothing is retained from them, but the walk
        // still collects one temporary entry per declaration — so every
        // declaration must charge its temporary as it arrives, or a few
        // stored bytes buy unbounded allocation.
        fn vi(mut value: u64) -> Vec<u8> {
            let mut out = Vec::new();
            loop {
                let byte = (value & 0x7f) as u8;
                value >>= 7;
                if value == 0 {
                    out.push(byte);
                    return out;
                }
                out.push(byte | 0x80);
            }
        }
        let per = [0x12u8, 0x04, 0x08, 0x01, 0x18, 0x00];
        let mut env: Vec<u8> = vec![0x08, 0x09];
        for _ in 0..1_000 {
            env.extend(per);
        }
        let mut stream = vi(env.len() as u64);
        stream.extend(&env);
        let mut out = Vec::new();
        let mut charged = Vec::new();
        let mut saw = false;
        parse_objects("t.iwa", &stream, &mut out, &mut saw, &mut |used| {
            charged.push(used);
            Ok(())
        })
        .expect("zero-length messages of an unwalked type parse");
        assert!(saw);
        assert!(out.is_empty(), "unwalked type 1 keeps nothing");
        assert_eq!(charged.len(), 1_000, "every declaration charged its temporary entry; charges seen: {}", charged.len());
        assert!(
            charged.iter().all(|&used| used >= per.len()),
            "a charge below the declaration's own size would be an apology, not accounting: {charged:?}"
        );

        // And the charge refuses mid-walk: a budget that fits 10 temporary
        // entries refuses the 11th declaration, before the vector holds it.
        let mut held = 0usize;
        let err = parse_objects("t.iwa", &stream, &mut Vec::new(), &mut saw, &mut |used| {
            held += used;
            if held > 10 * 64 {
                return Err(Error::from(Guard::BudgetExceeded { limit: 10 * 64 }));
            }
            Ok(())
        })
        .err();
        assert!(matches!(err, Some(Error::Guard(Guard::BudgetExceeded { .. }))), "{err:?}");
    }

    #[test]
    fn a_long_version_field_is_charged_at_its_declaration() {
        // The declaration's charged bytes include the version copy: a
        // MessageInfo whose version field does not fit the remaining
        // budget refuses AT the declaration, before the walk holds
        // anything. The version is not bounded by the 65,536-byte chunk:
        // its field can run the length of the decompressed part, so the
        // copy must be charged before it exists — kept borrowed until
        // the retention charge pays for it. (The ordering itself is
        // visible in the code; allocation timing is not externally
        // observable, and no test pretends otherwise.)
        fn vi(mut value: u64) -> Vec<u8> {
            let mut out = Vec::new();
            loop {
                let byte = (value & 0x7f) as u8;
                value >>= 7;
                if value == 0 {
                    out.push(byte);
                    return out;
                }
                out.push(byte | 0x80);
            }
        }
        let version = vec![0xABu8; 4_000];
        let mut mi = vec![0x08, 0x01]; // type 1, unwalked
        mi.push(0x12);
        mi.extend(vi(version.len() as u64));
        mi.extend(&version);
        mi.extend([0x18, 0x00]); // payload length 0
        let mut env = vec![0x08, 0x09]; // identifier 9
        env.push(0x12);
        env.extend(vi(mi.len() as u64));
        env.extend(&mi);
        let stream: Vec<u8> = [vi(env.len() as u64), env].concat();
        let err = parse_objects("t.iwa", &stream, &mut Vec::new(), &mut false, &mut |used| {
            if used > 4_000 {
                return Err(Error::from(Guard::BudgetExceeded { limit: 4_000 }));
            }
            Ok(())
        })
        .err();
        assert!(
            matches!(err, Some(Error::Guard(Guard::BudgetExceeded { .. }))),
            "the version bytes count against the budget at the declaration; got {err:?}"
        );
        // Control: a budget that covers 64 + 4,000 walks the declaration
        // and still retains nothing (type 1 is unwalked).
        let mut out = Vec::new();
        parse_objects("t.iwa", &stream, &mut out, &mut false, &mut |_| Ok(())).expect("the declaration fits a real budget");
        assert!(out.is_empty(), "unwalked type 1 keeps nothing");
    }

    #[test]
    fn an_empty_envelope_is_housekeeping_not_framing_failure() {
        // ArchiveInfo{ id=3 } with no MessageInfo: legal, owns no payload.
        let env = [0x08, 0x03];
        let stream: Vec<u8> = [vec![env.len() as u8], env.to_vec()].concat();
        let mut saw = false;
        assert!(parse_objects("t.iwa", &stream, &mut Vec::new(), &mut saw, &mut |_| Ok(())).is_ok(), "absent optional fields are normal");
        assert!(!saw, "an envelope with no MessageInfo owns no object");
    }

    #[test]
    fn housekeeping_objects_leave_nothing_behind_and_walked_ones_pay_their_overhead() {
        // The fan-out shape at the object level: thousands of housekeeping
        // envelopes must leave nothing in memory, while every walked object
        // charges what it really keeps — the payload plus its structure.
        fn vi(mut value: u64) -> Vec<u8> {
            let mut out = Vec::new();
            loop {
                let byte = (value & 0x7f) as u8;
                value >>= 7;
                if value == 0 {
                    out.push(byte);
                    return out;
                }
                out.push(byte | 0x80);
            }
        }
        fn envelope(identifier: u64, type_number: u64) -> Vec<u8> {
            // MessageInfo{ type, version 01 00 05, length 9 }, the shape
            // nine-byte housekeeping records share with walked objects.
            let mut mi = vec![0x08];
            mi.extend(vi(type_number));
            mi.extend([0x12, 0x03, 0x01, 0x00, 0x05, 0x18, 0x09]);
            let mut env = vec![0x08];
            env.extend(vi(identifier));
            env.push(0x12);
            env.push(mi.len() as u8);
            env.extend(&mi);
            [vec![env.len() as u8], env, vec![0u8; 9]].concat()
        }
        let mut stream = Vec::new();
        for id in 0..1_000u64 {
            stream.extend(envelope(id, 7001));
        }
        let mut out = Vec::new();
        let mut charged = Vec::new();
        let mut saw = false;
        parse_objects("t.iwa", &stream, &mut out, &mut saw, &mut |used| {
            charged.push(used);
            Ok(())
        })
        .expect("the housekeeping-only stream parses");
        assert!(saw, "a MessageInfo is an object of the index even when the reader keeps nothing of it");
        assert!(out.is_empty(), "unwalked objects leave no Object behind");
        // Every declaration still charges its temporary entry as it is
        // collected (the reviewer's declaration-storm accounting); what
        // nothing pays for is RETENTION — no payload, no Object, no
        // version copy. The temporary charge is one flat entry cost plus
        // the version bytes, and nothing else: 64 + 3 for these envelopes.
        assert_eq!(
            charged,
            vec![MESSAGE_INFO_TEMPORARY_OVERHEAD + 3; 1_000],
            "unwalked objects charge their temporary entry, once each, and retain nothing"
        );

        let mut stream = Vec::new();
        for id in 0..3u64 {
            stream.extend(envelope(id, 6002));
        }
        let mut out = Vec::new();
        let mut charged = Vec::new();
        parse_objects("t.iwa", &stream, &mut out, &mut saw, &mut |used| {
            charged.push(used);
            Ok(())
        })
        .expect("three walked tiles parse");
        assert_eq!(out.len(), 3);
        let mut expected = Vec::new();
        for _ in 0..3 {
            expected.push(MESSAGE_INFO_TEMPORARY_OVERHEAD + 3);
            expected.push(9 + 3 + WALKED_RETENTION_OVERHEAD);
        }
        assert_eq!(
            charged, expected,
            "each object charges its temporary entry as it is declared, then, if walked, its payload, its version bytes and its structure"
        );

        // And the charge can refuse: a budget that fits two of the three
        // objects refuses the third, naming itself, before it is kept.
        let per_object = MESSAGE_INFO_TEMPORARY_OVERHEAD + 3 + 9 + 3 + WALKED_RETENTION_OVERHEAD;
        let mut held = 0usize;
        let mut out = Vec::new();
        let err = parse_objects("t.iwa", &stream, &mut out, &mut saw, &mut |used| {
            held += used;
            if held > 2 * per_object {
                return Err(Error::from(Guard::BudgetExceeded { limit: 2 * per_object as u64 }));
            }
            Ok(())
        })
        .err();
        assert!(matches!(err, Some(Error::Guard(Guard::BudgetExceeded { .. }))), "{err:?}");
        assert_eq!(out.len(), 2, "the refused object was never kept");
    }
}
