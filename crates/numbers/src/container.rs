//! The `.numbers` package is an ordinary zip archive. The specification proves
//! its container only in one shape: every entry STORED (method 0), no data
//! descriptors, no encryption — so this reader walks the central directory
//! itself, no decompressor, and anything outside the proven shape is a typed
//! [`Guard`] or [`FormatError`], never a silent pass.
//!
//! A separate zip dependency is not needed for a stored-only reader and the
//! licence rules hold a new crate out until its licence is on the standards
//! list, so the whole reader, CRC-32 included, lives here.
//!
//! Resource bound: one package-wide budget of [`MAX_TOTAL`] bytes, charged by
//! every byte this reader copies or decompresses and by every byte it keeps —
//! entry payloads, names, rows, slot arrays and the cell tails the rows
//! retain, each paid once at the parse that keeps it, plus the sibling
//! crate's per-entry [`MAX_PART`]. A lookup on an opened document charges
//! nothing new. The numbers match `gridcraft-xlsx`'s documented
//! `craft_opc::Limits` (512 MiB per part, 1 GiB per package), so one hostile
//! file costs the same whichever reader opens it.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use crate::error::{Error, FormatError, Guard};

/// The most bytes read for one entry: the sibling crate's `MAX_PART`.
pub(crate) const MAX_PART: u64 = 512 * 1024 * 1024;
/// The most bytes this reader will copy or decompress for one package: the
/// sibling crate's `MAX_TOTAL`. A zip may name 65,534 entries sharing one
/// local header, so the budget is charged per copied byte, not per entry.
pub(crate) const MAX_TOTAL: u64 = 1024 * 1024 * 1024;

/// The package-wide retained-byte budget: one counter every retained byte
/// pays into once, at the parse that keeps it — payload copies, entry
/// names, rows and the cell tails the rows retain. Charged through an
/// `Arc`-shared counter behind a `Mutex`, so the document stays `Sync`
/// without racing an overflow check against an increment.
#[derive(Clone, Debug)]
pub(crate) struct Budget {
    remaining: Arc<Mutex<u64>>,
    limit: u64,
}

impl Budget {
    /// A fresh budget of `limit` bytes.
    pub(crate) fn with_limit(limit: u64) -> Self {
        Budget { remaining: Arc::new(Mutex::new(limit)), limit }
    }

    /// The bytes still available. A snapshot, not a reservation. Used
    /// only by the budget test, which measures the open's exact spend
    /// instead of recounting fields.
    #[cfg(test)]
    pub(crate) fn remaining(&self) -> u64 {
        *self.remaining.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Charges `used` bytes, refusing with [`Guard::BudgetExceeded`] when
    /// the charge would cross the limit. A poisoned lock (a panic
    /// elsewhere while it was held) keeps the counter usable: it guards a
    /// plain counter, never a broken invariant.
    pub(crate) fn charge(&self, used: u64) -> Result<(), Error> {
        let mut remaining = self.remaining.lock().unwrap_or_else(PoisonError::into_inner);
        match (*remaining).checked_sub(used) {
            Some(rest) => {
                *remaining = rest;
                Ok(())
            }
            None => Err(Guard::BudgetExceeded { limit: self.limit }.into()),
        }
    }
}

/// One package's `.iwa` parts, keyed by archive name, with the remaining
/// byte budget the whole package shares.
pub(crate) struct Package {
    entries: BTreeMap<String, Vec<u8>>,
    budget: Budget,
}

impl Package {
    /// Opens a zip package, refusing every entry the proven container does not
    /// cover: any compression method but stored, encryption, data descriptors,
    /// zip64, duplicate names, aliased local headers — and a package with no
    /// parts under `Index/` with the `.iwa` suffix, which is a zip archive,
    /// not a document.
    pub(crate) fn open(bytes: &[u8]) -> Result<Package, Error> {
        Package::open_with_budget(bytes, MAX_TOTAL)
    }

    /// The open with a caller-chosen budget limit. The reader uses
    /// [`MAX_TOTAL`]; the name-charge test drives a smaller one so a
    /// retained name must refuse before the archive is kept.
    pub(crate) fn open_with_budget(bytes: &[u8], limit: u64) -> Result<Package, Error> {
        let eocd = find_eocd(bytes)?;
        let total = read_u16(bytes, eocd + 10)?;
        let cd_size = read_u32(bytes, eocd + 12)? as u64;
        let cd_offset = read_u32(bytes, eocd + 16)? as usize;
        if total == u16::MAX || cd_size == u64::from(u32::MAX) || cd_offset == u32::MAX as usize {
            return Err(Guard::Zip64.into());
        }
        // A zip64 end record's locator sits in the 20 bytes directly
        // before the end record. Spotting it there refuses the honest
        // name — Zip64 — before the range check below, which would
        // otherwise report a zip64 package as a directory-range error.
        if eocd >= 20 && bytes[eocd - 20..].starts_with(b"PK\x06\x07") {
            return Err(Guard::Zip64.into());
        }
        // The directory's declared end, computed ONCE, with checked
        // addition: two non-sentinel u32 fields can sum past usize::MAX
        // on a 32-bit target (offset 0xFFFF_FFF0 with size 0x20), where a
        // plain + would panic with overflow checks on or wrap the
        // comparison off. In the supported zip layout the central
        // directory ends exactly at the end-of-central-directory record —
        // all 49 measured documents do — so a range ending earlier hides
        // entries (an index part, and the tables in it) outside the
        // walked bytes, and a range reaching past the record describes a
        // directory this file does not hold. Both refuse here, before the
        // walk, whether or not the entry total is self-consistent.
        let cd_end = cd_offset
            .checked_add(usize::try_from(cd_size).unwrap_or(usize::MAX))
            .filter(|&end| end == eocd)
            .ok_or(FormatError::CentralDirectoryRange { offset: cd_offset, size: cd_size, eocd })?;
        let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let budget = Budget::with_limit(limit);
        let mut names: HashSet<String> = HashSet::new();
        let mut local_offsets: HashSet<u32> = HashSet::new();
        let mut pos = cd_offset;
        let mut first_entry = true;
        for _ in 0..total {
            // The declared entry total must describe the directory the
            // record sizes below: walking the stated entries has to
            // consume exactly the stated bytes. An understated total
            // would leave trailing entries — index parts holding whole
            // tables — unread inside an `Ok` document; all 49 measured
            // documents state their directory exactly, so a disagreement
            // is corruption and the honest answer is a refusal.
            if pos >= cd_end {
                return Err(FormatError::CentralDirectorySizeMismatch { total, declared: cd_size, consumed: (pos - cd_offset) as u64 }.into());
            }
            if pos.checked_add(46).is_none_or(|end| end > bytes.len()) {
                return Err(FormatError::CentralDirectoryTruncated { offset: pos }.into());
            }
            if read_u32(bytes, pos)? != 0x0201_4b50 {
                return Err(FormatError::CentralDirectorySignature { offset: pos }.into());
            }
            let flags = read_u16(bytes, pos + 8)?;
            let method = read_u16(bytes, pos + 10)?;
            let crc = read_u32(bytes, pos + 16)?;
            let comp_size = read_u32(bytes, pos + 20)?;
            let uncomp_size = read_u32(bytes, pos + 24)?;
            let name_len = read_u16(bytes, pos + 28)? as usize;
            let extra_len = read_u16(bytes, pos + 30)? as usize;
            let comment_len = read_u16(bytes, pos + 32)? as usize;
            let local_offset = read_u32(bytes, pos + 42)?;
            let tail_len = add2(name_len, extra_len, comment_len).ok_or(FormatError::CentralDirectoryTruncated { offset: pos })?;
            let end = add3(pos, 46, tail_len).ok_or(FormatError::CentralDirectoryTruncated { offset: pos })?;
            if end > bytes.len() {
                return Err(FormatError::CentralDirectoryTruncated { offset: pos }.into());
            }
            let raw_name = bytes.get(pos + 46..pos + 46 + name_len).ok_or(FormatError::CentralDirectoryTruncated { offset: pos })?;
            let name = String::from_utf8(raw_name.to_vec()).map_err(|_| FormatError::NameNotUtf8 { offset: pos + 46 })?;
            // Every entry name is retained memory: the duplicate-name set
            // keeps one String per entry, and each index part keeps a
            // second copy as its map key. The reviewer measured 2,000
            // non-index entries with 40-kilobyte names — 160 MB of input
            // opening at 308 MiB resident while the budget saw only the
            // index part. A name pays for its bytes before either copy.
            budget.charge(u64::try_from(name.len()).unwrap_or(u64::MAX))?;
            if !names.insert(name.clone()) {
                return Err(Guard::DuplicateEntryName { name }.into());
            }

            // The gate: the proven container is stored, unencrypted, with no
            // data descriptor and no zip64 extra field.
            if method != 0 {
                return Err(Guard::CompressedEntry { name, method }.into());
            }
            if flags & 0x01 != 0 {
                return Err(Guard::EncryptedEntry { name }.into());
            }
            if flags & 0x08 != 0 {
                return Err(Guard::DataDescriptor { name }.into());
            }
            if has_zip64_extra(bytes, pos + 46 + name_len, extra_len)? {
                return Err(Guard::Zip64.into());
            }
            // Neither the extra field nor the comment ever appears in
            // the central directory of the measured layout — all 2,130
            // entries of the 49 documents carry 0 for both. Inside the
            // directory either one is also a hiding place: sized to
            // cover the next entry's header, it lets the walk step over
            // that entry while every total still adds up, and the hidden
            // index part never opens. No entry may claim room here.
            if extra_len != 0 || comment_len != 0 {
                let extra_field = read_u16(bytes, pos + 30)?;
                let entry_comment = read_u16(bytes, pos + 32)?;
                return Err(FormatError::CentralDirectoryEntryTail { name, extra: extra_field, comment: entry_comment }.into());
            }
            // The measured directory begins with the file's first entry:
            // every one of the 49 documents names local header 0 in its
            // first entry. A later start means the bytes before the
            // declared directory hold an entry no total will ever show.
            if first_entry && local_offset != 0 {
                return Err(FormatError::CentralDirectoryStart { offset: local_offset }.into());
            }
            first_entry = false;

            // Read the entry's bytes only where the reader has a proven use
            // for them: the `.iwa` parts. Previews and metadata plists sit in
            // the same container but carry no cell content; their method is
            // still gated above, their payload is not needed.
            // The index of this format is the set of `.iwa` parts under
            // `Index/` — every measured document keeps every object part
            // there (`Index/…` and `Index/Tables/…`), and a zip whose parts
            // sit elsewhere is an archive, not a document. The rule and the
            // `NoIndexParts` message now say the same thing.
            // Both halves of an index name are structural. Measured over
            // the 49 documents: every entry that starts `Index/` ends
            // `.iwa` and every entry that ends `.iwa` starts `Index/` —
            // the two sets are identical (2,130 entries, 0 exceptions).
            // A name that splits the pair is a flipped byte in the name
            // that used to select an index part; read past in silence,
            // it drops a whole table and the reader still answers `Ok`.
            if name.starts_with("Index/") && !name.ends_with(".iwa") {
                return Err(FormatError::IndexNameWithoutIwa { name }.into());
            }
            if name.ends_with(".iwa") && !name.starts_with("Index/") {
                return Err(FormatError::IwaNameOutsideIndex { name }.into());
            }
            if name.starts_with("Index/") && name.ends_with(".iwa") {
                if u64::from(uncomp_size) > MAX_PART {
                    return Err(FormatError::PartTooLarge { declared: u64::from(uncomp_size), limit: MAX_PART }.into());
                }
                if comp_size != uncomp_size {
                    return Err(FormatError::StoredSizeMismatch { name }.into());
                }
                // Entries may share one local header; copying it under each
                // name would re-read and re-CRC the same bytes as many times
                // as the archive invents names. Refuse instead.
                if !local_offsets.insert(local_offset) {
                    return Err(Guard::AliasedLocalOffset { name }.into());
                }
                let size =
                    usize::try_from(uncomp_size).map_err(|_| FormatError::PartTooLarge { declared: u64::from(uncomp_size), limit: MAX_PART })?;
                // Charge before the copy, not after it: the budget is a
                // peak-memory ceiling, and copying first would let the
                // peak sit one whole part — up to 512 MiB — above it.
                // The charge covers the stored bytes AND the map key's
                // second copy of the name: `entries` retains a `String`
                // per part beside its payload.
                budget.charge(size as u64 + u64::try_from(name.len()).unwrap_or(u64::MAX))?;
                let data = local_data(bytes, local_offset as usize, name.clone(), comp_size, uncomp_size)?;
                let actual = crc32(&data);
                if actual != crc {
                    return Err(FormatError::CrcMismatch { name, expected: crc, actual }.into());
                }
                entries.insert(name, data);
            }
            pos = end;
        }
        // And the stated entries must have consumed exactly the stated
        // directory: fewer bytes means trailing entries — index parts
        // holding whole tables — sat unread inside an `Ok` document.
        // All 49 measured documents consume their directory exactly, so a
        // leftover is corruption, and the honest answer is this refusal.
        if pos != cd_end {
            return Err(FormatError::CentralDirectorySizeMismatch { total, declared: cd_size, consumed: (pos - cd_offset) as u64 }.into());
        }
        if entries.is_empty() {
            // A zip of `readme.txt`, or an empty zip: a legal archive, but not
            // a package of this format — zero tables is only legitimate when
            // an index exists to say so.
            return Err(Guard::NoIndexParts.into());
        }
        Ok(Package { entries, budget })
    }

    /// Takes the `.iwa` parts out, in archive-name order (which is why
    /// `Index/…` parts cluster together and the walk does not depend on the
    /// zip's own order).
    pub(crate) fn take_iwa_parts(&mut self) -> Vec<(String, Vec<u8>)> {
        std::mem::take(&mut self.entries).into_iter().collect()
    }

    /// Charges `used` bytes against the package-wide budget.
    pub(crate) fn charge(&mut self, used: u64) -> Result<(), Error> {
        self.budget.charge(used)
    }

    /// The bytes the budget still has. The budget test measures the
    /// open's exact spend through this instead of recounting fields.
    #[cfg(test)]
    pub(crate) fn remaining(&self) -> u64 {
        self.budget.remaining()
    }
}

/// `a + b + c` without overflow (this crate also runs where `usize` is 32 bits).
fn add2(a: usize, b: usize, c: usize) -> Option<usize> {
    a.checked_add(b)?.checked_add(c)
}

fn add3(a: usize, b: usize, c: usize) -> Option<usize> {
    a.checked_add(b)?.checked_add(c)
}

/// Locates the end-of-central-directory record by scanning the tail, where the
/// spec's comment field may pad it back by up to 65,535 bytes.
fn find_eocd(bytes: &[u8]) -> Result<usize, FormatError> {
    const SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    let window = bytes.len().min(22 + 0xffff);
    let start = bytes.len() - window;
    // Scan back for the signature: it occupies four bytes ending at `i`, so
    // `i` only steps down while that window still ends past the scan start.
    let mut i = bytes.len();
    while i > start + 4 {
        i -= 1;
        if bytes[i - 4..i] == SIG {
            // A signature is not a record: a candidate is accepted only
            // when a complete 22-byte header sits there whose stated
            // comment length matches the bytes after it exactly. ZIP
            // comments that quote the signature — `50 4b 05 06 78`, for
            // instance — fail this test and the scan continues to the
            // real record below them.
            let candidate = i - 4;
            if bytes.len() - candidate >= 22 {
                let comment = u16::from_le_bytes([bytes[candidate + 20], bytes[candidate + 21]]);
                if u64::try_from(bytes.len() - candidate - 22) == Ok(u64::from(comment)) {
                    return Ok(candidate);
                }
            }
        }
    }
    Err(FormatError::NotZip { searched: window })
}

/// Walks one central-directory extra field for the zip64 record id, bounding
/// every step against the bytes that remain: a record that runs past the
/// field is truncated input, reported as such rather than ending the scan
/// quietly and hiding a later record.
fn has_zip64_extra(bytes: &[u8], at: usize, len: usize) -> Result<bool, FormatError> {
    let field = bytes
        .get(at..at.checked_add(len).ok_or(FormatError::CentralDirectoryTruncated { offset: at })?)
        .ok_or(FormatError::CentralDirectoryTruncated { offset: at })?;
    let mut i = 0;
    while i < field.len() {
        let rest = field.len() - i;
        if rest < 4 {
            return Err(FormatError::ExtraFieldTruncated { offset: at + i });
        }
        let id = read_u16(field, i)?;
        let flen = usize::from(read_u16(field, i + 2)?);
        let next = add2(i, 4, flen).ok_or(FormatError::ExtraFieldTruncated { offset: at + i })?;
        if next > field.len() {
            return Err(FormatError::ExtraFieldTruncated { offset: at + i });
        }
        if id == 0x0001 {
            return Ok(true);
        }
        i = next;
    }
    Ok(false)
}

/// The `len` stored bytes of an entry, located through its local file header.
fn local_data(bytes: &[u8], offset: usize, name: String, comp_size: u32, uncomp_size: u32) -> Result<Vec<u8>, Error> {
    let short = || Error::from(FormatError::LocalHeaderTruncated { name: name.clone(), offset });
    let mismatch = |detail: String| Error::from(FormatError::LocalHeaderMismatch { name: name.clone(), offset, detail });
    if offset.checked_add(30).is_none_or(|end| end > bytes.len()) {
        return Err(short());
    }
    // A missing `PK\x03\x04` is not a truncation: the bytes at the named
    // offset are not a local header at all, and the reader says so.
    if read_u32(bytes, offset)? != 0x0403_4b50 {
        return Err(Error::from(FormatError::LocalHeaderSignature { name, offset }));
    }
    let name_len = read_u16(bytes, offset + 26)? as usize;
    let extra_len = read_u16(bytes, offset + 28)? as usize;
    // The local header must agree with the central entry that named it.
    // Measured: all 2,130 entries of the 49 documents store the same
    // name bytes and the same two sizes in both headers — so a
    // disagreement is corruption, never a layout the reader serves.
    // Without this check, pointing a central entry at another entry's
    // local header served the hidden part's bytes under the surviving
    // name, and the CRC check passed because the central CRC was
    // copied too (round seven).
    let stored_name = bytes.get(offset + 30..offset + 30 + name_len).ok_or_else(short)?;
    if stored_name != name.as_bytes() {
        let seen = String::from_utf8_lossy(stored_name);
        let shown = if seen.chars().count() > 48 { format!("{}…", seen.chars().take(48).collect::<String>()) } else { seen.into_owned() };
        return Err(mismatch(format!("it stores the name {shown:?}, the entry names {name:?}")));
    }
    let (local_comp, local_uncomp) = (read_u32(bytes, offset + 18)?, read_u32(bytes, offset + 22)?);
    if local_comp != comp_size || local_uncomp != uncomp_size {
        return Err(mismatch(format!(
            "it declares {local_comp} compressed and {local_uncomp} uncompressed bytes, the entry declares {comp_size} and {uncomp_size}"
        )));
    }
    let len = usize::try_from(uncomp_size).map_err(|_| short())?;
    let data_start = add3(offset, 30, add2(name_len, extra_len, 0).ok_or_else(short)?).ok_or_else(short)?;
    let data_end = data_start.checked_add(len).ok_or_else(short)?;
    let data = bytes.get(data_start..data_end).ok_or_else(short)?;
    Ok(data.to_vec())
}

fn read_u16(bytes: &[u8], at: usize) -> Result<u16, FormatError> {
    let end = at.checked_add(2).ok_or(FormatError::CentralDirectoryTruncated { offset: at })?;
    let w = bytes.get(at..end).ok_or(FormatError::CentralDirectoryTruncated { offset: at })?;
    Ok(u16::from_le_bytes([w[0], w[1]]))
}

fn read_u32(bytes: &[u8], at: usize) -> Result<u32, FormatError> {
    let end = at.checked_add(4).ok_or(FormatError::CentralDirectoryTruncated { offset: at })?;
    let w = bytes.get(at..end).ok_or(FormatError::CentralDirectoryTruncated { offset: at })?;
    Ok(u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
}

/// CRC-32 (the IEEE polynomial zip uses), computed on the fly: only the stored
/// entries read here need it, and a table would be dead weight.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let next = crc >> 1;
            crc = if crc & 1 == 1 { next ^ 0xedb8_8320 } else { next };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_known_vector() {
        // "123456789" -> 0xCBF43926, the standard check value.
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn an_extra_record_running_past_the_field_is_reported() {
        // One record header claiming 8 bytes of payload inside a 6-byte field:
        // the scan must report the truncation, not silently miss a record.
        let field = [0x01, 0x00, 0x08, 0x00, 0x99, 0x00];
        let err = has_zip64_extra(&field, 0, field.len());
        assert!(matches!(err, Err(FormatError::ExtraFieldTruncated { .. })), "{err:?}");
    }

    // ---- The fixture-free gate tests (review round 3): every container
    // guard, driven by zip bytes built here, on a machine with none of the
    // `GRIDCRAFT_NUMBERS_*` files.

    fn u16le(v: u16) -> Vec<u8> {
        v.to_le_bytes().to_vec()
    }
    fn u32le(v: u32) -> Vec<u8> {
        v.to_le_bytes().to_vec()
    }

    /// One central-directory entry description; knobs default to what a
    /// correct STORED archive holds, and each gate test breaks one knob.
    struct Item {
        name: &'static str,
        data: Vec<u8>,
        method: u16,
        flags: u16,
        /// Written into the central sizes; `None` means "the data length".
        declared: Option<u32>,
        comp: Option<u32>,
        extra: Vec<u8>,
        /// Force the central entry's local-header offset; `None` means the
        /// offset where this item's own local header was written.
        local_at: Option<u32>,
        /// Write a local header for this entry at all.
        write_local: bool,
        good_crc: bool,
    }

    impl Item {
        fn stored(name: &'static str, data: &[u8]) -> Item {
            Item {
                name,
                data: data.to_vec(),
                method: 0,
                flags: 0,
                declared: None,
                comp: None,
                extra: Vec::new(),
                local_at: None,
                write_local: true,
                good_crc: true,
            }
        }
    }

    /// Builds a zip with a trailing end-of-central-directory comment.
    fn zip_of_comment(items: &[Item], comment: &[u8]) -> Vec<u8> {
        zip_of_inner(items, comment)
    }

    /// Builds a zip: all local headers in order, then the central directory,
    /// then the end-of-central-directory record.
    fn zip_of(items: &[Item]) -> Vec<u8> {
        zip_of_inner(items, &[])
    }

    fn zip_of_inner(items: &[Item], comment: &[u8]) -> Vec<u8> {
        let mut bytes: Vec<u8> = Vec::new();
        let mut local_offsets: Vec<u32> = Vec::new();
        for item in items {
            local_offsets.push(bytes.len() as u32);
            if !item.write_local {
                continue;
            }
            let name = item.name.as_bytes();
            bytes.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            bytes.extend_from_slice(&u16le(20)); // version needed
            bytes.extend_from_slice(&u16le(item.flags));
            bytes.extend_from_slice(&u16le(item.method));
            bytes.extend_from_slice(&u16le(0)); // time
            bytes.extend_from_slice(&u16le(0)); // date
            let crc = if item.good_crc { crc32(&item.data) } else { crc32(&item.data) ^ 0xff };
            bytes.extend_from_slice(&u32le(crc));
            let size = item.declared.unwrap_or(item.data.len() as u32);
            bytes.extend_from_slice(&u32le(item.comp.unwrap_or(size)));
            bytes.extend_from_slice(&u32le(size));
            bytes.extend_from_slice(&u16le(name.len() as u16));
            bytes.extend_from_slice(&u16le(0)); // local extra
            bytes.extend_from_slice(name);
            bytes.extend_from_slice(&item.data);
        }
        let cd_at = bytes.len() as u32;
        for (index, item) in items.iter().enumerate() {
            let name = item.name.as_bytes();
            let size = item.declared.unwrap_or(item.data.len() as u32);
            let crc = if item.good_crc { crc32(&item.data) } else { crc32(&item.data) ^ 0xff };
            bytes.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            bytes.extend_from_slice(&u16le(20)); // made by
            bytes.extend_from_slice(&u16le(20)); // needed
            bytes.extend_from_slice(&u16le(item.flags));
            bytes.extend_from_slice(&u16le(item.method));
            bytes.extend_from_slice(&u16le(0)); // time
            bytes.extend_from_slice(&u16le(0)); // date
            bytes.extend_from_slice(&u32le(crc));
            bytes.extend_from_slice(&u32le(item.comp.unwrap_or(size)));
            bytes.extend_from_slice(&u32le(size));
            bytes.extend_from_slice(&u16le(name.len() as u16));
            bytes.extend_from_slice(&u16le(item.extra.len() as u16));
            bytes.extend_from_slice(&u16le(0)); // comment
            bytes.extend_from_slice(&u16le(0)); // disk
            bytes.extend_from_slice(&u16le(0)); // internal attrs
            bytes.extend_from_slice(&u32le(0)); // external attrs
            let local_at = item.local_at.unwrap_or(local_offsets[index]);
            bytes.extend_from_slice(&u32le(local_at));
            bytes.extend_from_slice(name);
            bytes.extend_from_slice(&item.extra);
        }
        let cd_len = bytes.len() as u32 - cd_at;
        bytes.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        bytes.extend_from_slice(&u16le(0));
        bytes.extend_from_slice(&u16le(0));
        bytes.extend_from_slice(&u16le(items.len() as u16));
        bytes.extend_from_slice(&u16le(items.len() as u16));
        bytes.extend_from_slice(&u32le(cd_len));
        bytes.extend_from_slice(&u32le(cd_at));
        bytes.extend_from_slice(&u16le(comment.len() as u16));
        bytes.extend_from_slice(comment);
        bytes
    }

    fn iwa() -> Item {
        Item::stored("Index/Document.iwa", &[0x00, 0x00, 0x00, 0x00])
    }

    #[test]
    fn a_stored_package_under_index_opens_and_lists_its_index_parts() {
        let bytes = zip_of(&[
            Item::stored("Preview.jpg", b"picture"),
            iwa(),
            Item::stored("Index/Tables/Tile-1.iwa", b"\x00\x00"),
            Item::stored("Metadata.plist", b"plist"),
        ]);
        let mut package = Package::open(&bytes).expect("a measured-shape container opens");
        let names: Vec<String> = package.take_iwa_parts().into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["Index/Document.iwa", "Index/Tables/Tile-1.iwa"], "only parts under Index/ with the .iwa suffix are index parts");
    }

    #[test]
    fn a_zip_holding_only_a_readme_is_an_archive_not_a_package() {
        let bytes = zip_of(&[Item::stored("readme.txt", b"hello")]);
        assert!(matches!(Package::open(&bytes), Err(Error::Guard(Guard::NoIndexParts))));
        // The same .iwa bytes outside Index/ refuse BY NAME since round
        // six: a name ending `.iwa` outside the index is one of the two
        // split-name shapes the 49 measured documents never show, and a
        // named refusal is the owner's ordered answer, stronger than the
        // old silent skip past an empty index. (The first half — a zip of
        // only a readme — still takes NoIndexParts above.)
        let bytes = zip_of(&[Item::stored("Documents/Document.iwa", b"\x00\x00\x00\x00")]);
        let err = Package::open(&bytes).err();
        assert!(matches!(err, Some(Error::Format(FormatError::IwaNameOutsideIndex { .. }))), "{err:?}");
    }

    #[test]
    fn a_deflated_entry_refuses_by_name() {
        let mut item = iwa();
        item.method = 8;
        let bytes = zip_of(&[item]);
        assert!(matches!(Package::open(&bytes), Err(Error::Guard(Guard::CompressedEntry { method: 8, .. }))));
    }

    #[test]
    fn an_encrypted_entry_refuses_by_name() {
        let mut item = iwa();
        item.flags = 0x01;
        let bytes = zip_of(&[item]);
        assert!(matches!(Package::open(&bytes), Err(Error::Guard(Guard::EncryptedEntry { .. }))));
    }

    #[test]
    fn an_entry_with_a_data_descriptor_refuses_by_name() {
        let mut item = iwa();
        item.flags = 0x08;
        let bytes = zip_of(&[item]);
        assert!(matches!(Package::open(&bytes), Err(Error::Guard(Guard::DataDescriptor { .. }))));
    }

    #[test]
    fn a_zip64_extra_field_refuses_by_name() {
        let mut item = iwa();
        item.extra = vec![0x01, 0x00, 0x08, 0x00, 0, 0, 0, 0, 0, 0, 0, 0];
        let bytes = zip_of(&[item]);
        assert!(matches!(Package::open(&bytes), Err(Error::Guard(Guard::Zip64))));
    }

    #[test]
    fn a_repeated_entry_name_refuses_by_name() {
        let bytes = zip_of(&[iwa(), iwa()]);
        assert!(matches!(Package::open(&bytes), Err(Error::Guard(Guard::DuplicateEntryName { .. }))));
    }

    #[test]
    fn two_names_sharing_one_local_header_refuse_by_name() {
        // Two central entries, one local header: the second name would make
        // the reader re-copy and re-CRC the same bytes.
        let mut second = Item::stored("Index/Document-2.iwa", &[0x00, 0x00, 0x00, 0x00]);
        second.write_local = false;
        second.local_at = Some(0);
        let bytes = zip_of(&[iwa(), second]);
        assert!(matches!(Package::open(&bytes), Err(Error::Guard(Guard::AliasedLocalOffset { .. }))));
    }

    #[test]
    fn a_part_beyond_the_size_ceiling_refuses_before_any_copy() {
        let mut item = iwa();
        item.declared = Some(600 * 1024 * 1024); // past MAX_PART
        item.comp = Some(600 * 1024 * 1024);
        let bytes = zip_of(&[item]);
        assert!(matches!(Package::open(&bytes), Err(Error::Format(FormatError::PartTooLarge { .. }))));
    }

    #[test]
    fn a_stored_entry_whose_sizes_disagree_refuses() {
        let mut item = iwa();
        item.comp = Some(3); // declared compressed differs from uncompressed
        let bytes = zip_of(&[item]);
        assert!(matches!(Package::open(&bytes), Err(Error::Format(FormatError::StoredSizeMismatch { .. }))));
    }

    #[test]
    fn a_body_that_disagrees_with_its_crc_refuses() {
        let mut item = iwa();
        item.good_crc = false;
        let bytes = zip_of(&[item]);
        assert!(matches!(Package::open(&bytes), Err(Error::Format(FormatError::CrcMismatch { .. }))));
    }

    #[test]
    fn an_entry_name_that_is_not_utf8_refuses() {
        // Built by hand: the only place a raw name byte sequence can come
        // from is the central directory, so write one 0xFF byte there.
        let mut item = iwa();
        item.name = "";
        let mut bytes = zip_of(&[item]);
        // Rather than patching names in place, refuse at parse: a name of
        // invalid UTF-8 is tested with a purpose-built central entry.
        bytes.clear();
        let _ = bytes;
        // The archive above names every entry validly; here the local header
        // and central entry both carry one invalid byte.
        let raw: &[u8] = &[0xff];
        let mut body: Vec<u8> = Vec::new();
        body.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        body.extend_from_slice(&u16le(20));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u32le(crc32(b"\x00")));
        body.extend_from_slice(&u32le(1));
        body.extend_from_slice(&u32le(1));
        body.extend_from_slice(&u16le(raw.len() as u16));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(raw);
        body.extend_from_slice(b"\x00");
        let cd_at = body.len() as u32;
        body.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        body.extend_from_slice(&u16le(20));
        body.extend_from_slice(&u16le(20));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u32le(crc32(b"\x00")));
        body.extend_from_slice(&u32le(1));
        body.extend_from_slice(&u32le(1));
        body.extend_from_slice(&u16le(raw.len() as u16));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u32le(0));
        body.extend_from_slice(&u32le(0));
        body.extend_from_slice(raw);
        let cd_len = body.len() as u32 - cd_at;
        body.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u16le(0));
        body.extend_from_slice(&u16le(1));
        body.extend_from_slice(&u16le(1));
        body.extend_from_slice(&u32le(cd_len));
        body.extend_from_slice(&u32le(cd_at));
        body.extend_from_slice(&u16le(0));
        assert!(matches!(Package::open(&body), Err(Error::Format(FormatError::NameNotUtf8 { .. }))));
    }

    #[test]
    fn an_entry_total_that_understates_the_directory_refuses_rather_than_losing_entries() {
        // The maintainer's finding: the walk runs for the end record's
        // declared entry count, so a total below the real entry count
        // leaves the trailing entries unread — index parts holding whole
        // tables vanish from the document an `Ok` still returns. Every
        // measured document states its directory exactly (49 of 49), so a
        // disagreement is corruption and must refuse, not shorten.
        let items = [
            Item::stored("Index/A.iwa", &[0x00, 0x00, 0x00, 0x00]),
            Item::stored("Index/B.iwa", &[0x00, 0x00, 0x00, 0x00]),
            Item::stored("Index/C.iwa", &[0x00, 0x00, 0x00, 0x00]),
        ];
        let mut two = zip_of(&items);
        let eocd = find_eocd(&two).expect("the built archive's record");
        two[eocd + 10..eocd + 12].copy_from_slice(&2u16.to_le_bytes());
        let err = Package::open(&two).err();
        assert!(matches!(err, Some(Error::Format(FormatError::CentralDirectorySizeMismatch { total: 2, .. }))), "{err:?}");
        // Control: the same archive stating the truth reads.
        Package::open(&zip_of(&items)).expect("three entries declared as three read");
    }

    /// The three-entry archive every directory-total test shares: three
    /// index parts, one 4-byte payload each, 57 bytes of directory apiece.
    fn three_parts() -> [Item; 3] {
        [
            Item::stored("Index/A.iwa", &[0x00, 0x00, 0x00, 0x00]),
            Item::stored("Index/B.iwa", &[0x00, 0x00, 0x00, 0x00]),
            Item::stored("Index/C.iwa", &[0x00, 0x00, 0x00, 0x00]),
        ]
    }

    #[test]
    fn a_directory_whose_size_and_total_both_omit_the_last_entry_refuses() {
        // The count check alone is not enough: if BOTH end-record fields
        // omit the last entry, the walk consumes exactly the reduced
        // declared size, the consumed check passes, and the third index
        // part — a whole table with it — sits unread inside an `Ok`
        // document. The directory's range must end at the end record:
        // all 49 measured documents end theirs exactly there, so the gap
        // is corruption and refuses.
        let mut both = zip_of(&three_parts());
        let eocd = find_eocd(&both).expect("the built archive's record");
        both[eocd + 10..eocd + 12].copy_from_slice(&2u16.to_le_bytes());
        both[eocd + 12..eocd + 16].copy_from_slice(&114u32.to_le_bytes());
        let err = Package::open(&both).err();
        assert!(matches!(err, Some(Error::Format(FormatError::CentralDirectoryRange { .. }))), "{err:?}");
    }

    #[test]
    fn a_directory_declared_past_the_end_of_the_file_refuses_as_a_range() {
        // offset = 0xFFFF_FFF0 with size = 0x20: two non-sentinel fields
        // whose sum passes usize::MAX on a 32-bit target. The end is
        // computed once with checked addition before the walk, so this
        // refuses with the typed range error on every target — never an
        // overflow panic, never a wrapped comparison calling the far
        // declaration in-bounds.
        let mut far = zip_of(&three_parts());
        let eocd = find_eocd(&far).expect("the built archive's record");
        far[eocd + 12..eocd + 16].copy_from_slice(&0x20u32.to_le_bytes());
        far[eocd + 16..eocd + 20].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
        let err = Package::open(&far).err();
        assert!(matches!(err, Some(Error::Format(FormatError::CentralDirectoryRange { .. }))), "{err:?}");
    }

    #[test]
    fn a_central_entry_whose_comment_covers_the_next_entry_refuses() {
        // The walk is driven by the end record alone, so an entry that
        // CLAIMS the next entry's bytes as its own comment hides that
        // entry while every total still adds up: declare two entries,
        // give the first a comment covering the second, and the walk
        // ends exactly at the directory's end having read only A and C —
        // `Index/B.iwa`, a whole table, never opened. The 2,130 central
        // entries of the 49 measured documents carry no comment and no
        // extra field at all, so either one inside the directory is
        // corruption and refuses.
        let mut swallowed = zip_of(&three_parts());
        let eocd = find_eocd(&swallowed).expect("the built archive's record");
        let cd = usize::try_from(u32::from_le_bytes(swallowed[eocd + 16..eocd + 20].try_into().unwrap())).expect("the built offset");
        swallowed[cd + 32..cd + 34].copy_from_slice(&57u16.to_le_bytes()); // A's comment covers B
        swallowed[eocd + 10..eocd + 12].copy_from_slice(&2u16.to_le_bytes());
        let err = Package::open(&swallowed).err();
        assert!(matches!(err, Some(Error::Format(FormatError::CentralDirectoryEntryTail { .. }))), "{err:?}");
        // The same trick played with the extra field, which sits one
        // field earlier and hides the same bytes.
        let mut swallowed = zip_of(&three_parts());
        let eocd = find_eocd(&swallowed).expect("the built archive's record");
        let cd = usize::try_from(u32::from_le_bytes(swallowed[eocd + 16..eocd + 20].try_into().unwrap())).expect("the built offset");
        swallowed[cd + 30..cd + 32].copy_from_slice(&57u16.to_le_bytes()); // A's extra covers B
        // The claimed bytes form ONE well-formed tag-and-size field (id
        // 0x1234, length 53, 4 + 53 = 57), so nothing about the extra
        // field is malformed — the zip64 scan parses it happily — and
        // only the no-room-inside-the-directory gate can refuse it.
        swallowed[cd + 46 + 11..cd + 46 + 11 + 4].copy_from_slice(&[0x34, 0x12, 0x35, 0x00]);
        swallowed[eocd + 10..eocd + 12].copy_from_slice(&2u16.to_le_bytes());
        let err = Package::open(&swallowed).err();
        assert!(matches!(err, Some(Error::Format(FormatError::CentralDirectoryEntryTail { .. }))), "{err:?}");
    }

    #[test]
    fn a_directory_beginning_at_the_second_entry_hides_the_first_and_refuses() {
        // Moving the declared directory start to the SECOND entry with a
        // matching size hides the first from every check the walk can
        // see: the consumed bytes add up and the range still ends at the
        // end record. The measured layout answers it: every one of the
        // 49 documents begins its directory with the entry whose local
        // header sits at byte 0 — the file's first bytes are that header
        // — so a first entry naming any other offset means bytes before
        // the directory hold an entry the walk will never read.
        let mut shifted = zip_of(&three_parts());
        let eocd = find_eocd(&shifted).expect("the built archive's record");
        let cd = usize::try_from(u32::from_le_bytes(shifted[eocd + 16..eocd + 20].try_into().unwrap())).expect("the built offset");
        shifted[eocd + 12..eocd + 16].copy_from_slice(&114u32.to_le_bytes());
        shifted[eocd + 16..eocd + 20].copy_from_slice(&u32::try_from(cd + 57).expect("the second entry").to_le_bytes());
        let err = Package::open(&shifted).err();
        assert!(matches!(err, Some(Error::Format(FormatError::CentralDirectoryStart { .. }))), "{err:?}");
    }

    #[test]
    fn a_local_header_that_serves_anothers_bytes_under_the_wrong_name_refuses() {
        // The round-seven blocker: the end record points at the SECOND
        // entry, the surviving entry names local header 0, and its CRC
        // and both size fields carry the hidden part's values. The walk
        // read the local header blindly, so part A's bytes answered
        // under the name `Index/B.iwa` and `read_numbers` returned `Ok`
        // with one table where the archive holds two. Measured: all
        // 2,130 central entries of the 49 documents name and size their
        // local header exactly as the central entry states — so a
        // disagreement is corruption and refuses by name.
        let honest = [Item::stored("Index/A.iwa", &[0x00, 0x00, 0x00, 0x00]), Item::stored("Index/B.iwa", &[0x01, 0x01, 0x01, 0x01])];
        let mut hijacked = zip_of(&honest);
        let eocd = find_eocd(&hijacked).expect("the built archive's record");
        let cd = usize::try_from(u32::from_le_bytes(hijacked[eocd + 16..eocd + 20].try_into().unwrap())).expect("the built offset");
        hijacked[eocd + 12..eocd + 16].copy_from_slice(&57u32.to_le_bytes());
        hijacked[eocd + 16..eocd + 20].copy_from_slice(&u32::try_from(cd + 57).expect("the second entry").to_le_bytes());
        hijacked[eocd + 10..eocd + 12].copy_from_slice(&1u16.to_le_bytes());
        let b = cd + 57;
        hijacked[b + 42..b + 46].copy_from_slice(&0u32.to_le_bytes()); // B names local header 0
        let crc_a = u32::from_le_bytes(hijacked[cd + 16..cd + 20].try_into().unwrap());
        hijacked[b + 16..b + 20].copy_from_slice(&crc_a.to_le_bytes()); // ... and A's CRC
        let err = Package::open(&hijacked).err();
        assert!(matches!(err, Some(Error::Format(FormatError::LocalHeaderMismatch { .. }))), "{err:?}");
        Package::open(&zip_of(&honest)).expect("control: the honest two-part archive opens");
    }

    #[test]
    fn a_central_entry_lying_about_the_sizes_of_its_local_header_refuses() {
        // The size half of the same check: the entry declares sizes its
        // local header does not. Measured: 0 of the 49 documents ever
        // let the two halves disagree.
        let mut lying = zip_of(&[iwa()]);
        let eocd = find_eocd(&lying).expect("the built archive's record");
        let cd = usize::try_from(u32::from_le_bytes(lying[eocd + 16..eocd + 20].try_into().unwrap())).expect("the built offset");
        lying[cd + 20..cd + 24].copy_from_slice(&8u32.to_le_bytes());
        lying[cd + 24..cd + 28].copy_from_slice(&8u32.to_le_bytes());
        let err = Package::open(&lying).err();
        assert!(matches!(err, Some(Error::Format(FormatError::LocalHeaderMismatch { .. }))), "{err:?}");
    }

    #[test]
    fn entry_names_pay_their_own_way_as_they_arrive() {
        // The reviewer's third blocker: 2,000 non-index entries with
        // 40 KiB names opened at 308 MiB resident while the budget saw
        // only the index part — the duplicate-name set and the part map
        // both keep their keys uncharged. A retained name pays for its
        // bytes before it is inserted; a small budget must refuse on
        // the names, not absorb them silently.
        let big_a: &'static str = Box::leak("n".repeat(40_000).into_boxed_str());
        let big_b: &'static str = Box::leak("m".repeat(40_000).into_boxed_str());
        let bytes = zip_of(&[iwa(), Item::stored(big_a, b"note"), Item::stored(big_b, b"note")]);
        let err = Package::open_with_budget(&bytes, 60_000).err();
        assert!(matches!(err, Some(Error::Guard(Guard::BudgetExceeded { limit: 60_000 }))), "{err:?}");
        Package::open_with_budget(&bytes, MAX_TOTAL).expect("control: the same archive opens on the real budget");
    }

    #[test]
    fn an_index_part_renamed_off_the_iwa_suffix_refuses() {
        // The round-six reviewer's bit flips: 6 of 100,000 single-bit
        // flips in the container bytes of `A.numbers` landed inside a
        // central-directory name, and each made the reader answer `Ok`
        // with zero tables — the renamed part is not recognised as an
        // index part, so the walk skips it and no total misses it.
        // Measured across the 49 documents: NO entry starts `Index/`
        // without ending `.iwa`. A split name is corruption and refuses
        // by name; it never opens short.
        let mut renamed = three_parts();
        renamed[1] = Item::stored("Index/B.iwc", &[0x00, 0x00, 0x00, 0x00]);
        let err = Package::open(&zip_of(&renamed)).err();
        assert!(matches!(err, Some(Error::Format(FormatError::IndexNameWithoutIwa { .. }))), "{err:?}");
        Package::open(&zip_of(&three_parts())).expect("control: the named parts still open");
    }

    #[test]
    fn an_iwa_part_moved_out_of_the_index_refuses() {
        // The flip's mirror image: a byte inside `Index/` changes leaves
        // `B.iwa` ending `.iwa` outside its folder. The 49 measured
        // documents hold NO entry ending `.iwa` outside `Index/`; read
        // past in silence, the same whole-table loss follows.
        let mut moved = three_parts();
        moved[1] = Item::stored("Tables/B.iwa", &[0x00, 0x00, 0x00, 0x00]);
        let err = Package::open(&zip_of(&moved)).err();
        assert!(matches!(err, Some(Error::Format(FormatError::IwaNameOutsideIndex { .. }))), "{err:?}");
    }

    #[test]
    fn a_zip64_locator_before_the_end_record_refuses_as_zip64_not_as_a_range() {
        // A zip64 end record and its locator before the end record make
        // the declared range stop short of the record — but the honest
        // name for that shape is the zip64 guard the container already
        // carries, not the range error. The locator's signature sits at
        // eocd - 20: check it there, first.
        let located = zip_of(&three_parts());
        let eocd = find_eocd(&located).expect("the built archive's record");
        let mut patched = located[..eocd].to_vec();
        patched.extend([0x50, 0x4b, 0x06, 0x07]);
        patched.extend([0u8; 16]);
        patched.extend_from_slice(&located[eocd..]);
        let err = Package::open(&patched).err();
        assert!(matches!(err, Some(Error::Guard(Guard::Zip64))), "{err:?}");
    }

    #[test]
    fn a_zip_comment_holding_the_directory_signature_does_not_hide_the_record() {
        // `50 4b 05 06 78` as the archive comment: the backward scan meets
        // the comment's copy of the signature before the real
        // end-of-central-directory record. A candidate is accepted only
        // when a complete 22-byte record sits there whose comment length
        // matches the bytes that follow it exactly — so the real record,
        // 5 bytes further down, is the one returned.
        let bytes = zip_of_comment(&[iwa()], &[0x50, 0x4b, 0x05, 0x06, 0x78]);
        let package = Package::open(&bytes);
        assert!(package.is_ok(), "the comment's copy of the signature must not win: {:?}", package.err());
        // The real record still has to be the one a scan without the
        // validation would find only after rejecting the impostor.
        let position = find_eocd(&bytes).expect("the record is found");
        assert_eq!(bytes.len() - position, 22 + 5, "the record named is the real one, comment included");
    }

    #[test]
    fn a_chunk_with_an_unknown_tag_refuses_before_any_object_reads() {
        // The tag byte is the first byte of the first chunk: 0x01 is not
        // the measured 00, so the part refuses whole, naming itself. This
        // runs the whole reader on a zip built here.
        let mut item = iwa();
        item.data = vec![0x01, 0x00, 0x00, 0x00];
        let bytes = zip_of(&[item]);
        let err = crate::read_numbers(&bytes);
        assert!(matches!(err, Err(Error::Format(FormatError::ChunkTag { tag: 0x01, .. }))), "{err:?}");
    }

    #[test]
    fn not_a_zip_at_all_refuses() {
        assert!(matches!(Package::open(b"just some text, no end-of-central-directory"), Err(Error::Format(FormatError::NotZip { .. }))));
    }

    #[test]
    fn the_package_budget_refuses_the_next_charge_past_the_limit() {
        // The byte-wide budget guard is charged from two sites (entry copy
        // and chunk expansion); drive it through the same charge path the
        // reader uses, on a tiny valid package.
        let bytes = zip_of(&[iwa()]);
        let mut package = Package::open(&bytes).expect("the package opens");
        // Four index bytes were charged at open; the limit is the whole
        // budget, so charging the limit again cannot fit.
        let err = package.charge(MAX_TOTAL);
        assert!(matches!(err, Err(Error::Guard(Guard::BudgetExceeded { limit })) if limit == MAX_TOTAL), "{err:?}");
        // The rest is measured, not recounted: the open's exact spend
        // (stored bytes, the duplicate-name set's copy of the name and
        // the map key's copy) is whatever the handle reports as left,
        // and one byte more than that room must refuse.
        let room = package.remaining();
        assert!(room < MAX_TOTAL, "the open charged its bytes");
        package.charge(room).expect("the room that remains fits");
        let err = package.charge(room + 1);
        assert!(matches!(err, Err(Error::Guard(Guard::BudgetExceeded { .. }))), "{err:?}");
    }
}
