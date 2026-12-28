//! The `.numbers` package is an ordinary zip archive. The specification proves
//! its container only in one shape: every entry STORED (method 0), no data
//! descriptors, no encryption — so this reader walks the central directory
//! itself, no decompressor, and anything outside the proven shape is a typed
//! [`Guard`] or [`FormatError`], never a silent pass.
//!
//! The corpus this reader measured is 49 `.numbers` files, and its three
//! classes are not the same evidence. **40 files were written by Apple
//! Numbers** (1,734 entries): some authored in the application, several
//! produced by importing a project-authored xlsx through the application's own
//! importer and saving it — the record calls those app-authored. **8 files were
//! rebuilt by our own tools** from an application-written file (346 entries):
//! `I_splice` and `J_reframe` (`build_tests.py`), `A_nopreview` and
//! `K_nopreview` (`nopreview.py`, which drops the three `preview*.jpg` entries,
//! 44 entries becoming 41), `K_swap` (a hand patch through our zip editor),
//! `D_splice` and `E_recompress` (rewritten by Python's `zipfile`, visible as
//! file mode 0600 where the application writes 0), and `H_container` (our zip
//! editor's rebuild, byte-identical to `A.numbers`). **1 file is a copy** of an
//! application-written file (50 entries): `fixtures/L_amp.numbers`, identical to
//! `L_amp.numbers`. The zip's `create_system` and `create_version` fields do
//! not separate the classes — every file on this host reports 0 and 62, because
//! our editors copy those headers verbatim — so the classes come from the lab
//! record of how each file was made, checked against the entry count, the
//! `preview*` entries, the container's file mode and the file digests.
//!
//! Why the split matters: a rule that rests on how the application writes a
//! file cites the 40 application-written documents, and a rule that only needs
//! to hold over everything we hold cites all 49 files in the sweep. Each
//! measurement below names which of the two it measured, and the entry counts
//! go with it: 1,734 entries in the 40, 2,130 in the 49.
//!
//! A separate zip dependency is not needed for a stored-only reader and the
//! licence rules hold a new crate out until its licence is on the standards
//! list, so the whole reader, CRC-32 included, lives here.
//!
//! Local order: the directory lists its entries in the order their local
//! records sit in the file, and the walk requires it. The local region — the
//! bytes before the directory — must be covered exactly once by the records
//! the directory names, with no gap and no overlap. Measured: all 40
//! application-written documents list their entries in local order and cover
//! that region exactly (40 of 40, 1,734 entries), and no file among all 49 in
//! the sweep carries bytes before the first local header. So
//! an out-of-order listing, a listing that skips a record, or a
//! self-extracting stub ahead of the first header refuses:
//! [`FormatError::CentralDirectoryStart`] for a region that starts late,
//! [`FormatError::LocalRegionGap`] for a record the walk would skip or
//! overlap, [`FormatError::LocalRegionStopsShort`] for a record after the
//! last listed entry. The walk does not sort the entries afterwards to let
//! those through: a directory that does not describe the file in front of it
//! is corruption, and a walk that repaired the order would read a damaged
//! document as a sound one.
//!
//! What the container cannot prove: it holds no authoritative list of index
//! part names. Those names live inside the IWA objects, which this stage
//! reads only after the container has handed the parts over. An index part
//! whose name is damaged in both halves — neither the `Index/` prefix nor
//! the `.iwa` suffix — is therefore a well formed non-index entry here:
//! every gate it passes says the entry is correct, and nothing in the
//! container says a part is missing from the index. The reader opens such a
//! package, and the document layer refuses the consequence — a table whose
//! tile lived in that part answers [`Guard::TileMissing`] for the rows it
//! covered. What the container does close is every way an entry has of
//! widening its own span over a neighbour's record: a stored entry declares
//! its size twice and the two must agree for every entry, and its local extra
//! field — the second size an entry declares for itself, since the payload is
//! measured through it — is allowed only as absent or as the one 20-byte zip64
//! record the application writes, and that record's two 64-bit sizes must be
//! the entry's own: a record stating other numbers is a second size for one
//! entry, and it refuses. A damaged name is not a widened span: the
//! entry occupies exactly the bytes its own headers describe, and only its
//! name is wrong.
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

/// The zip64 extended information extra field's header id, as the zip format
/// names it. The central directory of the corpus carries no record with this
/// id anywhere (0 of the 2,130 entries), and a central entry that declared one
/// refuses as [`Guard::Zip64`], because there the record would be the size.
const ZIP64_EXTRA_ID: u16 = 0x0001;
/// The payload size of the one local record the corpus carries: two 8-byte
/// sizes, the zip64 uncompressed and compressed size for the entry. Measured
/// over all 276 occurrences (240 of them in the 1,734 entries of the
/// application-written documents): the two values equal that entry's own
/// declared uncompressed and compressed size in every one, and no entry in the
/// corpus declares `0xFFFFFFFF` in either size or in its local header offset.
/// Under the zip64 layout a record is consulted only in place of a 32-bit
/// field holding that sentinel, so this record changes nothing about how the
/// entry is measured — it repeats a size the entry already states, and
/// `local_data` requires that it does: the pair is compared with the entry's
/// own two fields and a disagreement refuses as
/// [`FormatError::LocalZip64SizeMismatch`]. The record is not a timestamp
/// field, and its bytes are not a fixed pattern: the 276 occurrences hold 88
/// distinct payloads, because they are sizes and the entries differ.
const ZIP64_LOCAL_RECORD_LEN: u16 = 16;
/// The whole field: the 4-byte record header plus that payload.
const ZIP64_LOCAL_FIELD_LEN: u16 = ZIP64_LOCAL_RECORD_LEN + 4;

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
        // The directory's declared end, computed ONCE, with checked
        // addition: two non-sentinel u32 fields can sum past usize::MAX
        // on a 32-bit target (offset 0xFFFF_FFF0 with size 0x20), where a
        // plain + would panic with overflow checks on or wrap the
        // comparison off. In the supported zip layout the central
        // directory ends exactly at the end-of-central-directory record —
        // all 40 application-written documents do, and so does every file in
        // the sweep — so a range ending earlier hides
        // entries (an index part, and the tables in it) outside the
        // walked bytes, and a range reaching past the record describes a
        // directory this file does not hold. Both refuse here, before the
        // walk, whether or not the entry total is self-consistent.
        let declared_end = cd_offset.checked_add(usize::try_from(cd_size).unwrap_or(usize::MAX));
        // A zip64 end record's locator sits in the 20 bytes directly
        // before the end record. Those bytes are only a locator where the
        // declared directory does not reach them: a central entry whose
        // NAME ends under the probe — `PK\x06\x07` in the last entry's
        // name — is directory content, and refusing it answers a real
        // document with `Zip64` while it uses no zip64 structure at all.
        // So the probe reads the declared end computed above, the same
        // value the range check uses. Measured: all 40 application-written
        // documents end their directory exactly at the record, as does every
        // file in the sweep, and none carries the signature inside a name.
        if declared_end.is_some_and(|end| end < eocd)
            && bytes.get(eocd.saturating_sub(20)..eocd).is_some_and(|before| before.starts_with(b"PK\x06\x07"))
        {
            return Err(Guard::Zip64.into());
        }
        let cd_end = declared_end.filter(|&end| end == eocd).ok_or(FormatError::CentralDirectoryRange { offset: cd_offset, size: cd_size, eocd })?;
        let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let budget = Budget::with_limit(limit);
        let mut names: HashSet<String> = HashSet::new();
        let mut local_offsets: HashSet<u32> = HashSet::new();
        // The byte where the covered local records stop: the region
        // `[0, cd_offset)` must be covered exactly, so the walk starts at 0
        // and every entry must name the record at the covered end.
        let mut covered_end: usize = 0;
        let mut pos = cd_offset;
        let mut first_entry = true;
        for _ in 0..total {
            // The declared entry total must describe the directory the
            // record sizes below: walking the stated entries has to
            // consume exactly the stated bytes. An understated total
            // would leave trailing entries — index parts holding whole
            // tables — unread inside an `Ok` document; all 40
            // application-written documents state their directory exactly, and
            // so does every file in the sweep, so a disagreement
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
            // Every entry name is retained memory: the duplicate-name set
            // keeps one String per entry, and each index part keeps a
            // second copy as its map key. A probe of that shape — 2,000
            // non-index entries with 40,000-byte names, 152 MiB of input —
            // reaches 307 MiB resident before the no-index guard refuses it,
            // and before this charge the budget saw only the index parts.
            // A name pays for its bytes before either copy, on
            // the byte length of the borrowed directory slice: no `String`
            // is built for a name the budget cannot carry.
            budget.charge(u64::try_from(raw_name.len()).unwrap_or(u64::MAX))?;
            // The name is validated as UTF-8 on that borrowed slice too,
            // so an invalid name is reported from the bytes it was read
            // from, without owning them first.
            let name: &str = std::str::from_utf8(raw_name).map_err(|_| FormatError::NameNotUtf8 { offset: pos + 46 })?;
            if !names.insert(name.to_string()) {
                return Err(Guard::DuplicateEntryName { name: name.to_string() }.into());
            }

            // The gate: the proven container is stored, unencrypted, with no
            // data descriptor, and its central entries carry no zip64 extra
            // field. The local headers are not the same story: 276 of the
            // 2,130 entries carry a local zip64 record, and it is accepted —
            // `local_data` and [`ZIP64_EXTRA_ID`] say what it holds and why it
            // changes nothing. In the central entry the same id would be the
            // size, so it refuses here.
            if method != 0 {
                return Err(Guard::CompressedEntry { name: name.to_string(), method }.into());
            }
            if flags & 0x01 != 0 {
                return Err(Guard::EncryptedEntry { name: name.to_string() }.into());
            }
            if flags & 0x08 != 0 {
                return Err(Guard::DataDescriptor { name: name.to_string() }.into());
            }
            if has_zip64_extra(bytes, pos + 46 + name_len, extra_len)? {
                return Err(Guard::Zip64.into());
            }
            // Neither the extra field nor the comment ever appears in
            // the central directory of the measured layout — all 1,734 entries
            // of the 40 application-written documents carry 0 for both, as do
            // all 2,130 entries of the sweep. Inside the
            // directory either one is also a hiding place: sized to
            // cover the next entry's header, it lets the walk step over
            // that entry while every total still adds up, and the hidden
            // index part never opens. No entry may claim room here.
            if extra_len != 0 || comment_len != 0 {
                let extra_field = read_u16(bytes, pos + 30)?;
                let entry_comment = read_u16(bytes, pos + 32)?;
                return Err(FormatError::CentralDirectoryEntryTail { name: name.to_string(), extra: extra_field, comment: entry_comment }.into());
            }
            // A stored entry declares the same size twice: compressed and
            // uncompressed. For every entry, not only the index parts, the
            // two must agree. Everything downstream measures the entry with
            // `uncomp_size` — the local header's payload range, and the
            // coverage of the local region — so an entry that claims more
            // uncompressed bytes than it stores reaches over the records
            // that follow it and hides them inside its own span. Measured:
            // no application-written document has an entry where the two sizes
            // differ (0 of 40 documents, 1,734 entries, every one stored), and
            // no file in the sweep does either, so a disagreement is corruption
            // and not a layout this reader serves.
            if comp_size != uncomp_size {
                return Err(FormatError::StoredSizeMismatch { name: name.to_string() }.into());
            }
            // The measured directory begins with the file's first entry:
            // every one of the 40 application-written documents names local
            // header 0 in its first entry, as does every file in the sweep. A later start means the bytes before the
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
            // Both halves of an index name are structural. Measured over the
            // 40 application-written documents (1,734 entries): every entry
            // that starts `Index/` ends `.iwa` and every entry that ends
            // `.iwa` starts `Index/` — the two sets are identical, 0
            // exceptions, and the same holds over the sweep's 2,130 entries.
            // A name that splits the pair is a flipped byte in the name
            // that used to select an index part; read past in silence,
            // it drops a whole table and the reader still answers `Ok`.
            if name.starts_with("Index/") && !name.ends_with(".iwa") {
                return Err(FormatError::IndexNameWithoutIwa { name: name.to_string() }.into());
            }
            if name.ends_with(".iwa") && !name.starts_with("Index/") {
                return Err(FormatError::IwaNameOutsideIndex { name: name.to_string() }.into());
            }
            let is_index_part = name.starts_with("Index/") && name.ends_with(".iwa");
            if is_index_part {
                if u64::from(uncomp_size) > MAX_PART {
                    return Err(FormatError::PartTooLarge { declared: u64::from(uncomp_size), limit: MAX_PART }.into());
                }
                // Entries may share one local header; copying it under each
                // name would re-read and re-CRC the same bytes as many times
                // as the archive invents names. Refuse instead.
                if !local_offsets.insert(local_offset) {
                    return Err(Guard::AliasedLocalOffset { name: name.to_string() }.into());
                }
            }
            // Every central entry's local header is read and compared here,
            // before the classification below decides what becomes of the
            // payload. Comparing only the index-classified entries left a
            // hole: a name damaged so it loses BOTH halves of the index pair
            // — two bytes, `Index/…` and `…iwa` — is not an index part, its
            // local header was never looked at, and the entry it pointed at
            // stayed unchecked. Measured: the name and both sizes agree in
            // the two headers for all 1,734 entries of the 40
            // application-written documents, and for the sweep's 2,130, so a
            // disagreement anywhere is corruption.
            let (data_start, data_end) = local_data(bytes, local_offset as usize, name.to_string(), comp_size, uncomp_size)?;
            // Coverage: the local records the directory names must cover
            // the local-entry region `[0, cd_offset)` exactly — no gap and
            // no overlap. Measured over the 40 application-written documents:
            // the referenced local spans tile that region exactly, 40 of 40,
            // with no gap and no overlap — and over all 49 files in the sweep
            // the same holds, 49 of 49. An entry that names a record past the covered
            // end means a record in the hole that no entry lists: a whole
            // index part, and the tables inside it, would sit unlisted and
            // the document still opens.
            if usize::try_from(local_offset) != Ok(covered_end) {
                return Err(FormatError::LocalRegionGap { entry: name.to_string(), declared_at: local_offset as usize, expected: covered_end }.into());
            }
            covered_end = data_end;
            if is_index_part {
                let size =
                    usize::try_from(uncomp_size).map_err(|_| FormatError::PartTooLarge { declared: u64::from(uncomp_size), limit: MAX_PART })?;
                // Charge before the copy, not after it: the budget is a
                // peak-memory ceiling, and copying first would let the
                // peak sit one whole part — up to 512 MiB — above it.
                // The charge covers the stored bytes AND the map key's
                // second copy of the name: `entries` retains a `String`
                // per part beside its payload.
                budget.charge(size as u64 + u64::try_from(name.len()).unwrap_or(u64::MAX))?;
                let data = bytes
                    .get(data_start..data_end)
                    .ok_or(FormatError::LocalHeaderTruncated { name: name.to_string(), offset: local_offset as usize })?
                    .to_vec();
                let actual = crc32(&data);
                if actual != crc {
                    return Err(FormatError::CrcMismatch { name: name.to_string(), expected: crc, actual }.into());
                }
                entries.insert(name.to_string(), data);
            }
            pos = end;
        }
        // And the stated entries must have consumed exactly the stated
        // directory: fewer bytes means trailing entries — index parts
        // holding whole tables — sat unread inside an `Ok` document.
        // All 40 application-written documents consume their directory
        // exactly, and so does every file in the sweep, so a leftover is
        // corruption, and the honest answer is this refusal.
        if pos != cd_end {
            return Err(FormatError::CentralDirectorySizeMismatch { total, declared: cd_size, consumed: (pos - cd_offset) as u64 }.into());
        }
        // The other half of the tiling: the records the directory names must
        // reach the directory's start. A region that stops short holds a
        // local record no entry lists — an index part the walk never saw.
        if covered_end != cd_offset {
            return Err(FormatError::LocalRegionStopsShort { covered_end, expected: cd_offset }.into());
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

/// The two 64-bit little-endian values of a record payload, or `None` when
/// the file does not hold all sixteen bytes.
fn pair_u64s(bytes: &[u8], at: usize) -> Option<(u64, u64)> {
    let first = <[u8; 8]>::try_from(bytes.get(at..at + 8)?).ok()?;
    let second = <[u8; 8]>::try_from(bytes.get(at + 8..at + 16)?).ok()?;
    Some((u64::from_le_bytes(first), u64::from_le_bytes(second)))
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
        if id == ZIP64_EXTRA_ID {
            return Ok(true);
        }
        i = next;
    }
    Ok(false)
}

/// The stored bytes of an entry, located through its local file header:
/// returns the validated `[data_start, data_end)` range, so the walk can
/// both copy the payload and account for the record's coverage. The header
/// must exist, carry the local signature, and agree with the central entry
/// on the name bytes and on both sizes.
fn local_data(bytes: &[u8], offset: usize, name: String, comp_size: u32, uncomp_size: u32) -> Result<(usize, usize), Error> {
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
    let extra_len = read_u16(bytes, offset + 28)?;
    // The payload of this entry is measured through its extra field: it
    // starts at `30 + name_len + extra_len`. So that length is a second size
    // the entry declares for itself, and unchecked it is the hiding place the
    // central extra field was — a field as wide as the record that follows
    // hides that record inside this entry's span, and the tiling rule then
    // measures a region the file never used.
    //
    // Measured over the 2,130 entries of all 49 files: 1,854 declare no local
    // extra field and 276 declare exactly one 20-byte zip64 record (id 0x0001,
    // 16 bytes); no other length and no other record id appears, in the 40
    // application-written documents or in the 9 files our own tools rebuilt or
    // duplicated. Its payload is the pair of 64-bit sizes, and measured over
    // all 276 occurrences it repeats that entry's own declared sizes in every
    // one, with no entry holding the 0xFFFFFFFF sentinel that is the only case
    // in which a zip64 record is consulted — see [`ZIP64_LOCAL_RECORD_LEN`].
    // So the field is allowed only as absent or as exactly that record, and it
    // is never walked and accepted record by record, because a well-formed
    // record can declare itself as wide as the entry it hides. That record's
    // 4-byte header plus its 16 bytes fill
    // the 20 bytes exactly, so a field that passes this test holds no room
    // for anything else.
    // Where the entry declares an extra field, its one record's payload is
    // read here and settled below, after the name and the two size fields.
    // The tuple is the record's own offset and its two 64-bit values.
    let mut zip64_record: Option<(usize, u64, u64)> = None;
    if extra_len != 0 {
        let field_at = offset + 30 + name_len;
        // A record header is four bytes. Read one only when the entry declares
        // room for it: after a field of one, two or three bytes come the name
        // or the payload, and four bytes taken from there would be a record id
        // and a size the file never declared.
        let header = if extra_len >= 4 {
            bytes.get(field_at..field_at + 4).map(|w| (u16::from_le_bytes([w[0], w[1]]), u16::from_le_bytes([w[2], w[3]])))
        } else {
            None
        };
        // The declared field also has to be there. Twenty declared bytes that
        // reach past the last byte of the file are a field the file does not
        // hold, and the refusal says that, rather than reporting a truncated
        // payload the reader never measured.
        let field_present = field_at.checked_add(usize::from(extra_len)).is_some_and(|end| end <= bytes.len());
        let accepted = field_present && extra_len == ZIP64_LOCAL_FIELD_LEN && header == Some((ZIP64_EXTRA_ID, ZIP64_LOCAL_RECORD_LEN));
        let sizes = if accepted { pair_u64s(bytes, field_at + 4) } else { None };
        zip64_record = match sizes {
            Some(pair) => Some((field_at, pair.0, pair.1)),
            None => {
                let (header_id, record_len) = match header {
                    Some((id, len)) => (Some(id), Some(len)),
                    None => (None, None),
                };
                return Err(Error::from(FormatError::LocalEntryExtra { name, offset, extra: extra_len, header_id, record_len }));
            }
        };
    }
    // The local header must agree with the central entry that named it.
    // Measured: all 1,734 entries of the 40 application-written documents
    // store the same name bytes and the same two sizes in both headers, as do
    // the sweep's 2,130 — so a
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
    // The record's payload is the zip64 pair: the entry's uncompressed size,
    // then its compressed size, each 64 bits. The entry declares both sizes
    // again in its 32-bit fields, and measured over the corpus the record
    // repeats them in 276 of 276 occurrences, disagreeing in none. So a record
    // that states other numbers is a second, contradictory size for one entry,
    // and the reader names both pairs rather than choosing.
    //
    // This settles after the name and both size fields on purpose. A header
    // that serves another entry's bytes usually disagrees with the record in it
    // as well, and a record complaint there would point at a size while the
    // file is serving the wrong bytes: the header is named first, by what it
    // is.
    //
    // The one shape where the zip64 layout expects the record to hold what a
    // 32-bit field cannot is the `0xFFFFFFFF` sentinel. No entry in the corpus
    // declares it, and such an entry is not made valid by the record: the pair
    // is not compared for it, and the entry refuses below on the size its own
    // 32-bit fields declare.
    if let Some((record_at, record_uncompressed, record_compressed)) = zip64_record
        && uncomp_size != u32::MAX
        && comp_size != u32::MAX
        && (record_uncompressed != u64::from(uncomp_size) || record_compressed != u64::from(comp_size))
    {
        return Err(Error::from(FormatError::LocalZip64SizeMismatch {
            name,
            offset: record_at,
            entry_uncompressed: uncomp_size,
            entry_compressed: comp_size,
            record_uncompressed,
            record_compressed,
        }));
    }

    let len = usize::try_from(uncomp_size).map_err(|_| short())?;
    let data_start = add3(offset, 30, add2(name_len, usize::from(extra_len), 0).ok_or_else(short)?).ok_or_else(short)?;
    let data_end = data_start.checked_add(len).ok_or_else(short)?;
    bytes.get(data_start..data_end).ok_or_else(short)?;
    Ok((data_start, data_end))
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

    /// One central-directory entry: a 46-byte header written at the
    /// measured offsets, then the raw name bytes at 46.
    fn central_entry(name: &[u8], crc: u32, size: u32, local_at: u32) -> Vec<u8> {
        let mut e = vec![0u8; 46 + name.len()];
        e[0..4].copy_from_slice(&0x0201_4b50u32.to_le_bytes());
        e[4..6].copy_from_slice(&20u16.to_le_bytes()); // made by
        e[6..8].copy_from_slice(&20u16.to_le_bytes()); // needed
        e[16..20].copy_from_slice(&crc.to_le_bytes());
        e[20..24].copy_from_slice(&size.to_le_bytes()); // compressed
        e[24..28].copy_from_slice(&size.to_le_bytes()); // uncompressed
        e[28..30].copy_from_slice(&u16le(name.len() as u16)); // name length
        e[42..46].copy_from_slice(&local_at.to_le_bytes());
        e[46..].copy_from_slice(name);
        e
    }

    /// One local file header: the measured 30-byte header at its offsets,
    /// then the name, then the payload.
    fn local_entry(name: &[u8], data: &[u8]) -> Vec<u8> {
        local_entry_extra(name, &[], data)
    }

    /// The same header with an extra field of the caller's bytes between the
    /// name and the payload, and the header's extra-field length set to match.
    fn local_entry_extra(name: &[u8], extra: &[u8], data: &[u8]) -> Vec<u8> {
        let mut e = vec![0u8; 30 + name.len() + extra.len() + data.len()];
        e[0..4].copy_from_slice(&0x0403_4b50u32.to_le_bytes());
        e[4..6].copy_from_slice(&20u16.to_le_bytes()); // version needed
        e[14..18].copy_from_slice(&crc32(data).to_le_bytes());
        e[18..22].copy_from_slice(&u32le(data.len() as u32)); // compressed
        e[22..26].copy_from_slice(&u32le(data.len() as u32)); // uncompressed
        e[26..28].copy_from_slice(&u16le(name.len() as u16));
        e[28..30].copy_from_slice(&u16le(extra.len() as u16));
        e[30..30 + name.len()].copy_from_slice(name);
        e[30 + name.len()..30 + name.len() + extra.len()].copy_from_slice(extra);
        e[30 + name.len() + extra.len()..].copy_from_slice(data);
        e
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
        // split-name shapes the 40 application-written documents never show,
        // and a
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

    /// A two-entry archive: `Index/Document.iwa` first, then a preview. The
    /// first entry carries the caller's local extra field.
    fn archive_with_local_extra(field: &[u8]) -> Vec<u8> {
        let first = local_entry_extra(b"Index/Document.iwa", field, &[0x00, 0x00, 0x00, 0x00]);
        let second = local_entry(b"Preview.jpeg", &[0xFF, 0xFE]);
        let cd_at = first.len() + second.len();
        let mut body = Vec::new();
        body.extend_from_slice(&first);
        body.extend_from_slice(&second);
        let mut directory = central_entry(b"Index/Document.iwa", crc32(&[0x00, 0x00, 0x00, 0x00]), 4, 0);
        directory.extend_from_slice(&central_entry(b"Preview.jpeg", crc32(&[0xFF, 0xFE]), 2, first.len() as u32));
        let cd_len = directory.len();
        body.extend_from_slice(&directory);
        let mut record = [0u8; 22];
        record[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        record[8..10].copy_from_slice(&u16le(2));
        record[10..12].copy_from_slice(&u16le(2));
        record[12..16].copy_from_slice(&u32le(cd_len as u32));
        record[16..20].copy_from_slice(&u32le(cd_at as u32));
        body.extend_from_slice(&record);
        body
    }

    #[test]
    fn a_local_extra_field_shorter_than_a_record_header_reports_no_record() {
        // One, two or three declared bytes hold no record header: the record
        // header is four bytes. The bytes that follow such a field belong to
        // the entry's name or its payload, so reporting a record id and size
        // read from there would put values in the refusal that the file never
        // declared. The refusal still happens, and it still names the entry
        // and the width it declared.
        for short in [1usize, 2, 3] {
            let field = vec![0x11u8; short];
            let bytes = archive_with_local_extra(&field);
            let err = Package::open(&bytes).err();
            let Some(Error::Format(FormatError::LocalEntryExtra { name, offset, extra, header_id, record_len })) = err else {
                panic!("a {short}-byte local extra field must refuse as the field it is: {err:?}");
            };
            assert_eq!(name, "Index/Document.iwa", "the entry that declares the short field is the one named");
            assert_eq!(offset, 0, "the report carries the local header that declares it");
            assert_eq!(usize::from(extra), short, "the report carries the width the entry declared, which is shorter than a record header");
            assert!(
                header_id.is_none() && record_len.is_none(),
                "a {short}-byte field holds no record header, so the report must carry none: {header_id:?} {record_len:?}"
            );
        }
    }

    #[test]
    fn a_local_extra_field_that_reaches_past_the_end_of_the_file_refuses_as_the_field() {
        // The shape is the accepted zip64 record, but the field it declares
        // does not fit in the file: its four header bytes are not there. That
        // is not a truncated payload — the reader never reaches a payload —
        // and it is not a record with values to report. It is a field the file
        // does not hold, and the refusal says so.
        //
        // Such a field cannot occur in a well-formed file: the entry's name
        // must be in the file, and the end record's 22 bytes follow the
        // directory. It becomes reachable when a directory entry points at a
        // local header planted inside the bytes of another entry's name, which
        // is what this archive does — a name is arbitrary bytes.
        let mut planted = [0u8; 30];
        planted[0..4].copy_from_slice(&0x0403_4b50u32.to_le_bytes());
        planted[26..28].copy_from_slice(&u16le(20)); // the name length it declares
        planted[28..30].copy_from_slice(&u16le(20)); // and its extra-field length
        let mut second_name = b"Preview.jpeg".to_vec();
        second_name.extend_from_slice(&planted);

        let first = local_entry(b"Index/A.iwa", &[0x00, 0x00, 0x00, 0x00]);
        let e1 = central_entry(b"Index/A.iwa", crc32(&[0x00, 0x00, 0x00, 0x00]), 4, 0);
        // The planted header begins inside the second central entry's name:
        // past the first entry, past the first central header, past the second
        // central header, and 12 bytes into the name.
        let planted_at = first.len() + e1.len() + 46 + b"Preview.jpeg".len();
        let e2 = central_entry(&second_name, crc32(&[0xFF, 0xFE]), 2, planted_at as u32);
        let mut body = Vec::new();
        body.extend_from_slice(&first);
        body.extend_from_slice(&e1);
        body.extend_from_slice(&e2);
        let cd_at = first.len();
        let cd_len = e1.len() + e2.len();
        let mut record = [0u8; 22];
        record[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        record[8..10].copy_from_slice(&u16le(2));
        record[10..12].copy_from_slice(&u16le(2));
        record[12..16].copy_from_slice(&u32le(cd_len as u32));
        record[16..20].copy_from_slice(&u32le(cd_at as u32));
        body.extend_from_slice(&record);

        // Self-check the construction: the planted header's declared field
        // starts at or past the last byte of the file.
        let field_at = planted_at + 30 + 20;
        assert!(field_at + 4 > body.len(), "the declared field must reach past the end: {field_at} + 4 vs {}", body.len());
        assert!(planted_at + 30 <= body.len(), "the planted header itself is inside the file");

        let err = Package::open(&body).err();
        let Some(Error::Format(FormatError::LocalEntryExtra { name, offset, extra, header_id, record_len })) = err else {
            panic!("a local extra field that reaches past the end must refuse as the field: {err:?}");
        };
        assert_eq!(offset, planted_at, "the report carries the local header that declares the field");
        assert!(name.starts_with("Preview.jpeg"), "the entry whose local header was planted is the one named: {name:?}");
        assert_eq!(usize::from(extra), 20, "the report carries the declared width");
        assert!(
            header_id.is_none() && record_len.is_none(),
            "the header bytes are not in the file, so no record is reported: {header_id:?} {record_len:?}"
        );
    }

    /// The 20-byte zip64 record the corpus carries, built from the two sizes
    /// the entry declares for itself.
    fn zip64_field(uncompressed: u64, compressed: u64) -> Vec<u8> {
        let mut field = Vec::new();
        field.extend_from_slice(&[0x01, 0x00, 0x10, 0x00]);
        field.extend_from_slice(&uncompressed.to_le_bytes());
        field.extend_from_slice(&compressed.to_le_bytes());
        field
    }

    #[test]
    fn a_hijacked_local_header_that_also_fails_the_zip64_pair_refuses_as_the_mismatch() {
        // Two entries. The first is honest and carries the accepted zip64
        // record, stating its own 4 bytes. The second names that first
        // entry's local header, so the bytes under its name belong to another
        // entry — and the record in that header states 4 bytes while this
        // entry declares 2. The pair disagreement is real, but it is a
        // consequence of the hijack. The refusal has to name the hijacked
        // header, because that is the defect; a record complaint would point
        // at a size while the file is serving the wrong bytes.
        let a_data = [0x01u8, 0x02, 0x03, 0x04];
        let first = local_entry_extra(b"Index/Document.iwa", &zip64_field(4, 4), &a_data);
        let second = local_entry(b"Preview.jpeg", &[0xFF, 0xFE]);
        let cd_at = first.len() + second.len();
        let mut body = Vec::new();
        body.extend_from_slice(&first);
        body.extend_from_slice(&second);
        let mut directory = central_entry(b"Index/Document.iwa", crc32(&a_data), 4, 0);
        directory.extend_from_slice(&central_entry(b"Preview.jpeg", crc32(&[0xFF, 0xFE]), 2, 0));
        let cd_len = directory.len();
        body.extend_from_slice(&directory);
        let mut record = [0u8; 22];
        record[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        record[8..10].copy_from_slice(&u16le(2));
        record[10..12].copy_from_slice(&u16le(2));
        record[12..16].copy_from_slice(&u32le(cd_len as u32));
        record[16..20].copy_from_slice(&u32le(cd_at as u32));
        body.extend_from_slice(&record);

        let err = Package::open(&body).err();
        assert!(
            matches!(err, Some(Error::Format(FormatError::LocalHeaderMismatch { .. }))),
            "a header serving another entry's bytes must be named as the mismatch it is, not as the record inside it: {err:?}"
        );
        let shown = format!("{err:?}");
        assert!(shown.contains("Preview.jpeg"), "the report names the entry whose header was hijacked: {shown}");
    }

    #[test]
    fn a_local_zip64_record_that_declares_other_sizes_than_the_entry_refuses_by_name() {
        // An otherwise honest archive: stored, no flags, both headers agreeing,
        // the CRC right, the region tiled — and a local zip64 record whose
        // 64-bit pair is not the entry's own 4 bytes. The reader has two sizes
        // for one entry here and must not pick one silently, so it refuses
        // naming both pairs as the file declares them. Both halves of the pair
        // are tried: an entry with an honest pair and a record that lies about
        // one of the two values is the same defect either way.
        let archive = |field: &[u8]| -> Vec<u8> {
            let data = [0x01u8, 0x02, 0x03, 0x04];
            let first = local_entry_extra(b"Index/Document.iwa", field, &data);
            let second = local_entry(b"Preview.jpeg", &[0xFF, 0xFE]);
            let cd_at = first.len() + second.len();
            let mut body = Vec::new();
            body.extend_from_slice(&first);
            body.extend_from_slice(&second);
            let mut directory = central_entry(b"Index/Document.iwa", crc32(&data), 4, 0);
            directory.extend_from_slice(&central_entry(b"Preview.jpeg", crc32(&[0xFF, 0xFE]), 2, first.len() as u32));
            let cd_len = directory.len();
            body.extend_from_slice(&directory);
            let mut record = [0u8; 22];
            record[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
            record[8..10].copy_from_slice(&u16le(2));
            record[10..12].copy_from_slice(&u16le(2));
            record[12..16].copy_from_slice(&u32le(cd_len as u32));
            record[16..20].copy_from_slice(&u32le(cd_at as u32));
            body.extend_from_slice(&record);
            body
        };
        for (label, field, declared) in [("uncompressed", zip64_field(64, 4), (64u64, 4u64)), ("compressed", zip64_field(4, 64), (4u64, 64u64))] {
            let bytes = archive(&field);
            let err = Package::open(&bytes).err();
            let Some(Error::Format(FormatError::LocalZip64SizeMismatch {
                name,
                offset,
                entry_uncompressed,
                entry_compressed,
                record_uncompressed,
                record_compressed,
            })) = err
            else {
                panic!("a record that states the wrong {label} size must refuse by name: {err:?}")
            };
            assert_eq!(name, "Index/Document.iwa", "the entry whose record disagrees is the one named");
            assert_eq!(
                offset,
                30 + b"Index/Document.iwa".len(),
                "the report carries where the record sits: past the 30-byte local header and the name, not the header's own start"
            );
            assert_eq!((entry_uncompressed, entry_compressed), (4, 4), "the entry's own pair, honest in both cases");
            assert_eq!((record_uncompressed, record_compressed), declared, "the pair as the record declares it, wrong on the {label} half");
        }
    }

    #[test]
    fn a_zip64_sentinel_size_is_measured_as_declared_and_not_from_the_record() {
        // The zip64 record is consulted only in place of a 32-bit field that
        // holds 0xFFFFFFFF, and no entry in the corpus does. This archive
        // declares the sentinel in both size fields while its zip64 record
        // carries the entry's real sizes. The reader measures the entry by
        // what the 32-bit fields declare — a payload that cannot fit — so the
        // record never becomes the size, and the entry refuses.
        let data = [0x01u8, 0x02, 0x03, 0x04];
        let mut field = Vec::new();
        field.extend_from_slice(&[0x01, 0x00, 0x10, 0x00]);
        field.extend_from_slice(&u64::try_from(data.len()).expect("a short payload").to_le_bytes());
        field.extend_from_slice(&u64::try_from(data.len()).expect("a short payload").to_le_bytes());
        let mut record = local_entry_extra(b"Preview.jpeg", &field, &data);
        record[18..22].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        record[22..26].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        let mut body = Vec::new();
        body.extend_from_slice(&record);
        let cd_at = record.len();
        let directory = central_entry(b"Preview.jpeg", crc32(&data), 0xFFFF_FFFF, 0);
        let cd_len = directory.len();
        body.extend_from_slice(&directory);
        let mut eocd = [0u8; 22];
        eocd[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        eocd[8..10].copy_from_slice(&u16le(1));
        eocd[10..12].copy_from_slice(&u16le(1));
        eocd[12..16].copy_from_slice(&u32le(cd_len as u32));
        eocd[16..20].copy_from_slice(&u32le(cd_at as u32));
        body.extend_from_slice(&eocd);

        let err = Package::open(&body).err();
        assert!(
            matches!(err, Some(Error::Format(FormatError::LocalHeaderTruncated { .. }))),
            "the 4 GiB the 32-bit field declares is what the reader measures, not the 4 bytes in the zip64 record: {err:?}"
        );
    }

    #[test]
    fn the_one_local_extra_record_the_application_writes_is_accepted() {
        // The other side of the gate: 47 of the 49 files in the corpus carry
        // this record on some entry, so a reader that refused it would refuse
        // the corpus. The 20 bytes are the record header (zip64, id 0x0001,
        // declaring 16) plus the 16 payload bytes, and the reader now checks
        // those 16 against the entry's own sizes, so the field carries the
        // sizes this entry declares. This is what breaks if the measured shape
        // moves, in either half.
        // The record as the corpus holds it: the header written out as literal
        // bytes and not read back from the constants, and a payload that is the
        // entry's own pair — measured over all 276 occurrences the record
        // repeats its entry's sizes, 88 distinct payloads because the sizes
        // differ per entry.
        let mut field: Vec<u8> = vec![0x01, 0x00, 0x10, 0x00];
        field.extend_from_slice(&zip64_field(4, 4)[4..]);
        assert_eq!(ZIP64_EXTRA_ID, u16::from_le_bytes([field[0], field[1]]), "the reader accepts the id the corpus shows, no other");
        assert_eq!(ZIP64_LOCAL_RECORD_LEN, u16::from_le_bytes([field[2], field[3]]), "the reader accepts the size the corpus shows, no other");
        assert_eq!(usize::from(ZIP64_LOCAL_FIELD_LEN), field.len(), "the accepted field is exactly that one record");
        let first = local_entry_extra(b"Index/Document.iwa", &field, &[0x00, 0x00, 0x00, 0x00]);
        let second = local_entry(b"Preview.jpeg", &[0xFF, 0xFE]);
        let cd_at = first.len() + second.len();
        let mut body = Vec::new();
        body.extend_from_slice(&first);
        body.extend_from_slice(&second);
        let mut directory = central_entry(b"Index/Document.iwa", crc32(&[0x00, 0x00, 0x00, 0x00]), 4, 0);
        directory.extend_from_slice(&central_entry(b"Preview.jpeg", crc32(&[0xFF, 0xFE]), 2, first.len() as u32));
        let cd_len = directory.len();
        body.extend_from_slice(&directory);
        let mut record = [0u8; 22];
        record[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        record[8..10].copy_from_slice(&u16le(2));
        record[10..12].copy_from_slice(&u16le(2));
        record[12..16].copy_from_slice(&u32le(cd_len as u32));
        record[16..20].copy_from_slice(&u32le(cd_at as u32));
        body.extend_from_slice(&record);
        Package::open(&body).expect("the record the application writes opens");
    }

    #[test]
    fn a_local_extra_field_wide_enough_to_swallow_a_record_refuses_by_name() {
        // The local header declares an extra field, and the reader measures
        // the entry's payload through it: the payload starts at
        // `30 + name_len + extra_len`. So that length is a second size an
        // entry declares for itself, and the same hiding place the central
        // extra field was.
        //
        // Here `Index/A.iwa` declares an extra field exactly as wide as the
        // whole local record of `Index/B.iwa`, so B's record sits inside A's
        // field and only A and the preview are listed. Every other gate says
        // the file is sound: both headers of each entry agree on name and
        // sizes, `comp_size == uncomp_size` holds, the CRC is A's own payload
        // (the field moves the payload, it does not change it), the covered
        // end lands on the preview's record, and the walk reaches the
        // directory exactly. `Index/B.iwa` — a whole table — is never read.
        //
        // Measured first, over the 2,130 entries of all 49 files: the local
        // extra field is 0 bytes on 1,854 entries and exactly 20 bytes on 276
        // — one zip64 record, id 0x0001 with a declared size of 16 — and no
        // other length and no other record id appears anywhere. The split
        // holds inside each class: 1,494 zeros and 240 of that record across
        // the 40 application-written documents, 316 and 30 across the 8 files
        // our tools rebuilt, 44 and 6 across the 1 duplicate. So the rule is
        // "absent, or exactly that record", not "absent": 47 of the 49 files
        // carry the record, and a reader that refused every non-zero field
        // would refuse the corpus.
        let (a_name, b_name, preview_name) = (b"Index/A.iwa", b"Index/B.iwa", b"Preview.jpeg");
        let a_data = [0x00u8, 0x00, 0x00, 0x00];
        let swallowed = local_entry(b_name, &[0x01, 0x02, 0x03, 0x04]);
        let first = local_entry_extra(a_name, &swallowed, &a_data);
        let second = local_entry(preview_name, &[0xFF, 0xFE]);
        let cd_at = first.len() + second.len();
        let mut body = Vec::new();
        body.extend_from_slice(&first);
        body.extend_from_slice(&second);
        // Self-check the construction: the swallowed record really is the
        // field A declares, and A's payload really follows it.
        let field_at = 30 + a_name.len();
        assert_eq!(&body[field_at..field_at + swallowed.len()], swallowed.as_slice(), "B's whole local record sits in A's extra field");
        assert_eq!(&body[field_at + swallowed.len()..first.len()], a_data, "A's payload follows the field");

        let mut directory = central_entry(a_name, crc32(&a_data), 4, 0);
        directory.extend_from_slice(&central_entry(preview_name, crc32(&[0xFF, 0xFE]), 2, first.len() as u32));
        let cd_len = directory.len();
        body.extend_from_slice(&directory);
        let mut record = [0u8; 22];
        record[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        record[8..10].copy_from_slice(&u16le(2));
        record[10..12].copy_from_slice(&u16le(2));
        record[12..16].copy_from_slice(&u32le(cd_len as u32));
        record[16..20].copy_from_slice(&u32le(cd_at as u32));
        body.extend_from_slice(&record);
        assert_eq!(body.len() - record.len(), cd_at + cd_len, "the end record follows the directory with no gap");

        let err = Package::open(&body).err();
        let Some(Error::Format(FormatError::LocalEntryExtra { name, extra, .. })) = err else {
            panic!("a local extra field wide enough to hide a record must refuse by name: {err:?}");
        };
        assert_eq!(name, "Index/A.iwa", "the entry that declares the field is the one named");
        assert_eq!(usize::from(extra), swallowed.len(), "the report carries the width the entry declared, which is the width of B's record");

        // Control: the same three entries, each with its own local record and
        // no field, open. Nothing about the payloads or names is the problem.
        let control_first = local_entry(a_name, &a_data);
        let control_second = local_entry(b_name, &[0x01, 0x02, 0x03, 0x04]);
        let control_third = local_entry(preview_name, &[0xFF, 0xFE]);
        let control_cd = control_first.len() + control_second.len() + control_third.len();
        let mut control = Vec::new();
        control.extend_from_slice(&control_first);
        control.extend_from_slice(&control_second);
        control.extend_from_slice(&control_third);
        let mut control_dir = central_entry(a_name, crc32(&a_data), 4, 0);
        control_dir.extend_from_slice(&central_entry(b_name, crc32(&[0x01, 0x02, 0x03, 0x04]), 4, control_first.len() as u32));
        control_dir.extend_from_slice(&central_entry(preview_name, crc32(&[0xFF, 0xFE]), 2, (control_first.len() + control_second.len()) as u32));
        let control_cd_len = control_dir.len();
        control.extend_from_slice(&control_dir);
        let mut control_record = [0u8; 22];
        control_record[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        control_record[8..10].copy_from_slice(&u16le(3));
        control_record[10..12].copy_from_slice(&u16le(3));
        control_record[12..16].copy_from_slice(&u32le(control_cd_len as u32));
        control_record[16..20].copy_from_slice(&u32le(control_cd as u32));
        control.extend_from_slice(&control_record);
        Package::open(&control).expect("three records with no extra field open");
    }

    /// The same local region twice, with a different directory over it.
    /// Three local records sit in order — an index part, a preview, and a
    /// second index part — and the caller says which of them the directory
    /// lists. `list_hidden` adds the third entry; `lie_about_the_preview`
    /// enlarges the preview's declared sizes in BOTH its headers, so the two
    /// headers still agree and only the compressed/uncompressed pair says
    /// the entry is not stored.
    /// Local record 3 always sits in the file, listed or not.
    fn records_then_directory(list_hidden: bool, lie_about_the_preview: bool) -> Vec<u8> {
        let first = local_entry(b"Index/Document.iwa", &[0x00, 0x00, 0x00, 0x00]);
        let second_at = first.len();
        let second = local_entry(b"Preview.quicklook", &[0xAA, 0xBB, 0xCC, 0xDD]);
        let third_at = second_at + second.len();
        let third = local_entry(b"Index/Hidden.iwa", &[0x01, 0x02, 0x03, 0x04]);
        let cd_at = third_at + third.len();
        // Where the preview's payload sits, and how wide it must claim to be
        // to reach the directory's start exactly.
        let second_data_at = second_at + 30 + b"Preview.quicklook".len();
        let lied = u32::try_from(cd_at - second_data_at).expect("the claimed size fits the file");
        let mut body = Vec::new();
        body.extend_from_slice(&first);
        body.extend_from_slice(&second);
        body.extend_from_slice(&third);
        if lie_about_the_preview {
            // Both headers, so the name-and-sizes comparison stays honest
            // and the only lie left is the pair of sizes itself.
            body[second_at + 22..second_at + 26].copy_from_slice(&lied.to_le_bytes());
        }
        let mut directory = central_entry(b"Index/Document.iwa", crc32(&[0x00, 0x00, 0x00, 0x00]), 4, 0);
        // The preview's central entry sits right after the first one: the
        // 46-byte header plus the first entry's name bytes.
        let second_entry_at = cd_at + 46 + b"Index/Document.iwa".len();
        directory.extend_from_slice(&central_entry(b"Preview.quicklook", crc32(&[0xAA, 0xBB, 0xCC, 0xDD]), 4, second_at as u32));
        if list_hidden {
            directory.extend_from_slice(&central_entry(b"Index/Hidden.iwa", crc32(&[0x01, 0x02, 0x03, 0x04]), 4, third_at as u32));
        }
        let cd_len = directory.len();
        body.extend_from_slice(&directory);
        if lie_about_the_preview {
            body[second_entry_at + 24..second_entry_at + 28].copy_from_slice(&lied.to_le_bytes());
        }
        let mut record = [0u8; 22];
        record[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        record[8..10].copy_from_slice(&u16le(if list_hidden { 3 } else { 2 }));
        record[10..12].copy_from_slice(&u16le(if list_hidden { 3 } else { 2 }));
        record[12..16].copy_from_slice(&u32le(cd_len as u32));
        record[16..20].copy_from_slice(&u32le(cd_at as u32));
        body.extend_from_slice(&record);
        body
    }

    #[test]
    fn an_entry_that_lies_about_its_sizes_refuses_even_when_it_is_not_an_index_part() {
        // The tiling rule measures each entry's span with `uncomp_size`, so
        // an entry that claims more uncompressed bytes than it stores
        // reaches over the records that follow it. Here the preview claims
        // exactly the width of the hidden index part behind it: the covered
        // end lands on the directory's start, the tiling rule sees a region
        // covered exactly, and the hidden part opens nothing.
        // A stored entry whose two sizes differ is not a layout we measured:
        // no application-written document has any entry where `comp_size` and
        // `uncomp_size` differ (0 of 40 documents, 1,734 entries), and no file
        // in the sweep does (0 of 2,130 entries), and every entry is stored.
        // Before the fix the gate read `is_index_part` only, so this opened.
        let bytes = records_then_directory(false, true);
        let err = Package::open(&bytes).err();
        assert!(
            matches!(err, Some(Error::Format(FormatError::StoredSizeMismatch { .. }))),
            "a non-index entry that declares 4 compressed and 53 uncompressed bytes must refuse by name: {err:?}"
        );
        // Control: the same records, with the third entry listed and no lie,
        // are an archive the reader serves.
        Package::open(&records_then_directory(true, false)).expect("the honest three-record archive opens");
    }

    #[test]
    fn a_local_record_after_the_last_listed_entry_refuses_by_its_own_rule() {
        // The tail of the region: the directory lists the first two records
        // and stops, while a third local record sits between the second and
        // the directory. The records stop short, and both numbers the report
        // carries are bytes the file declares — where the records ended, and
        // where they had to reach. No prose, no invented entry name.
        let bytes = records_then_directory(false, false);
        let err = Package::open(&bytes).err();
        let Some(Error::Format(FormatError::LocalRegionStopsShort { covered_end, expected })) = err else {
            panic!("the tail of the region must report its own variant: {err:?}");
        };
        assert!(covered_end < expected, "the records stopped at {covered_end}, short of the directory at {expected}");
        // Control: listing the third record covers the region and opens.
        Package::open(&records_then_directory(true, false)).expect("the complete listing opens");
    }

    #[test]
    fn an_omitted_middle_entry_leaves_a_hole_the_directory_must_answer_for() {
        // The round-nine blocker: the local-header rule caught a hidden
        // FIRST entry only. The local region holds A, B and C while the
        // directory lists A and C — entry B removed, its local record
        // left in place — with the counts and the declared range patched
        // to stay consistent. Every walked entry passes every name and
        // header gate; only the region between C's bytes and A's bytes
        // says an entry is missing. Measured first: all 40 application-written
        // documents cover the local region exactly (40 of 40, no gap, no
        // overlap), as does every file in the sweep (49 of 49), so a hole is
        // corruption and must refuse, not open short.
        let items = [
            Item::stored("Index/A.iwa", &[0x00, 0x00, 0x00, 0x00]),
            Item::stored("Index/B.iwa", &[0x00, 0x00, 0x00, 0x00]),
            Item::stored("Index/C.iwa", &[0x00, 0x00, 0x00, 0x00]),
        ];
        let mut bytes = zip_of(&items);
        // Remove B's central entry: its bytes sit at
        // 46 + len("Index/A.iwa") inside the directory.
        let eocd = find_eocd(&bytes).expect("the built archive's record");
        let cd_at = usize::try_from(u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap())).expect("the built offset");
        let b_at = cd_at + 46 + "Index/A.iwa".len();
        let b_len = 46 + "Index/B.iwa".len();
        bytes.drain(b_at..b_at + b_len);
        // The counts and the size stay consistent with the two entries
        // that remain; the directory still starts at A's entry, so the
        // offset field is untouched and the record sits 22 bytes after
        // the shifted end of the directory.
        let eocd = find_eocd(&bytes).expect("the record after the splice");
        bytes[eocd + 10..eocd + 12].copy_from_slice(&2u16.to_le_bytes());
        let size = u32::try_from(eocd - cd_at).expect("the patched size");
        bytes[eocd + 12..eocd + 16].copy_from_slice(&size.to_le_bytes());
        let err = Package::open(&bytes).err();
        assert!(matches!(err, Some(Error::Format(FormatError::LocalRegionGap { .. }))), "{err:?}");
        // Control: the same archive with all three entries opens.
        Package::open(&zip_of(&items)).expect("the complete archive opens");
    }

    #[test]
    fn an_entry_name_damaged_past_both_index_halves_still_has_its_local_header_compared() {
        // The round-nine blocker: a central name damaged so it loses BOTH
        // index halves — here `Index/Document.iwa` renamed to
        // `metadata.plist`, two byte changes — passes both name gates and
        // was classified as no part, so its local header was never
        // compared and the package opened `Ok` with that part's tables
        // gone. Every central entry's local header is now compared,
        // before classification; this one stores a different name and
        // must refuse.
        let local = Item::stored("Index/Document.iwa", b"payload");
        let mut damaged = Item::stored("metadata.plist", b"payload");
        damaged.local_at = Some(0); // names the record that stores `Index/Document.iwa`
        let bytes = zip_of(&[local, damaged]);
        let err = Package::open(&bytes).err();
        assert!(matches!(err, Some(Error::Format(FormatError::LocalHeaderMismatch { .. }))), "{err:?}");
    }

    #[test]
    fn a_signature_in_an_entry_name_is_not_a_zip64_locator() {
        // The over-refusal: the locator probe read the 20 bytes before
        // the end record, and the last central entry's NAME ends inside
        // those bytes — a stored package can hold `PK\x06\x07` in a name
        // while using no zip64 structure at all. A locator is only a
        // locator where the declared directory does not reach: all 40
        // application-written documents end their directory exactly at the end
        // record, as does every file in the sweep, so
        // bytes inside the declared directory are directory content.
        // Built by hand: the shared builder writes one name into both
        // headers, and no valid 20-byte index name can end under the
        // probe. Before the fix this refuses `Guard::Zip64` on the name.
        let data = [0x00u8, 0x00, 0x00, 0x00];
        // 26 bytes: the two index halves AND the signature exactly 20
        // bytes from the end record — `Index/` + `PK\x06\x07` + padding +
        // `.iwa`. A shorter valid name cannot reach the probe: the last
        // 20 bytes must hold the signature at their start and the suffix
        // at their end.
        let name: [u8; 26] = [b'I', b'n', b'd', b'e', b'x', b'/', 0x50, 0x4b, 0x06, 0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, b'.', b'i', b'w', b'a'];
        let mut body = local_entry(&name, &data);
        let cd_at = body.len() as u32;
        let central = central_entry(&name, crc32(&data), 4, 0);
        assert_eq!(central.len(), 46 + name.len(), "header 46 plus the raw name");
        body.extend_from_slice(&central);
        let cd_len = body.len() - usize::try_from(cd_at).unwrap();
        let record_at = body.len();
        let mut record = [0u8; 22];
        record[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        record[8..10].copy_from_slice(&1u16.to_le_bytes());
        record[10..12].copy_from_slice(&1u16.to_le_bytes());
        record[12..16].copy_from_slice(&u32le(cd_len as u32));
        record[16..20].copy_from_slice(&u32le(cd_at));
        body.extend_from_slice(&record);
        assert_eq!(body.len() - record_at, 22, "the record is the measured 22 bytes");
        assert_eq!(usize::try_from(cd_at).unwrap() + cd_len, record_at, "the directory reaches the record");
        let eocd = find_eocd(&body).expect("the built archive's record");
        assert_eq!(
            &body[eocd - 20..eocd],
            [0x50, 0x4b, 0x06, 0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x2e, 0x69, 0x77, 0x61],
            "the test archive really puts the locator signature at the start of the probe window"
        );
        Package::open(&body).expect("a package that uses no zip64 structure opens, signature in a name or not");
    }

    #[test]
    fn a_name_refuses_or_reports_its_utf8_before_its_bytes_are_owned() {
        // The ordering nit, made observable: the UTF-8 validation runs on
        // the borrowed directory slice and the byte length is charged
        // before the owned `String` is built — neither step may allocate.
        // Built by hand: the directory LEADS with one 60,000-byte invalid
        // name. Under the old order the owned copy was made first, so the
        // tiny budget never saw the name and the answer was `NameNotUtf8`
        // after a 60,000-byte allocation.
        let raw: Vec<u8> = vec![0xff; 60_000];
        let mut body = local_entry(b"", b"\x00");
        let cd_at = body.len();
        body.extend_from_slice(&central_entry(&raw, 1, 1, 0));
        let cd_len = body.len() - cd_at;
        // One end-of-central-directory record, fields at their measured
        // offsets: counts at 8 and 10, directory size at 12, offset at 16,
        // comment length at 20.
        let record_at = body.len();
        let mut record = [0u8; 22];
        record[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        record[8..10].copy_from_slice(&1u16.to_le_bytes()); // entries on disk
        record[10..12].copy_from_slice(&1u16.to_le_bytes()); // entries total
        record[12..16].copy_from_slice(&u32le(cd_len as u32));
        record[16..20].copy_from_slice(&u32le(cd_at as u32));
        body.extend_from_slice(&record);
        assert_eq!(body.len() - record_at, 22, "the record is the measured 22 bytes");
        let err = Package::open_with_budget(&body, 10_000).err();
        assert!(matches!(err, Some(Error::Guard(Guard::BudgetExceeded { limit: 10_000 }))), "{err:?}");
        // Control: on the real budget the same invalid name answers
        // `NameNotUtf8` — the borrowed-slice check still reports it.
        let err = Package::open(&body).err();
        assert!(matches!(err, Some(Error::Format(FormatError::NameNotUtf8 { .. }))), "{err:?}");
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
        // application-written document states its directory exactly (40 of
        // 40), as does every file in the sweep (49 of 49), so a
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
        // all 40 application-written documents end theirs exactly there, and
        // so does every file in the sweep, so the gap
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
        // `Index/B.iwa`, a whole table, never opened. The 1,734 central entries
        // of the 40 application-written documents carry no comment and no extra
        // field at all — nor do the sweep's 2,130 — so either one inside the
        // directory is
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
        // end record. The measured layout answers it: every one of the 40
        // application-written documents begins its directory with the entry
        // whose local header sits at byte 0 — the file's first bytes are that
        // header — and so does every file in the sweep, so a first entry that
        // names any other offset means bytes before the directory hold an
        // entry the walk will never read.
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
        // 1,734 central entries of the 40 application-written documents name
        // and size their local header exactly as the central entry states, as
        // do the sweep's 2,130 — so a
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
        // local header does not. Measured: no application-written document
        // ever lets the two halves disagree (0 of 40, 1,734 entries; 0 across
        // the sweep's 2,130).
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
        // Measured across the 40 application-written documents: NO entry starts
        // `Index/`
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
        // `B.iwa` ending `.iwa` outside its folder. The 40 application-written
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
        // eocd - 20 and the declared end falls before it: the probe reads
        // the declared end and runs before the range check.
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
