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
//! every byte this reader copies or decompresses, plus the sibling crate's
//! per-entry [`MAX_PART`]. The numbers match `gridcraft-xlsx`'s documented
//! `craft_opc::Limits` (512 MiB per part, 1 GiB per package), so one hostile
//! file costs the same whichever reader opens it.

use std::collections::{BTreeMap, HashSet};

use crate::error::{Error, FormatError, Guard};

/// The most bytes read for one entry: the sibling crate's `MAX_PART`.
pub(crate) const MAX_PART: u64 = 512 * 1024 * 1024;
/// The most bytes this reader will copy or decompress for one package: the
/// sibling crate's `MAX_TOTAL`. A zip may name 65,534 entries sharing one
/// local header, so the budget is charged per copied byte, not per entry.
pub(crate) const MAX_TOTAL: u64 = 1024 * 1024 * 1024;

/// One package's `.iwa` parts, keyed by archive name, with the remaining
/// byte budget the whole package shares.
pub(crate) struct Package {
    entries: BTreeMap<String, Vec<u8>>,
    budget: u64,
}

impl Package {
    /// Opens a zip package, refusing every entry the proven container does not
    /// cover: any compression method but stored, encryption, data descriptors,
    /// zip64, duplicate names, aliased local headers — and a package with no
    /// parts under `Index/` with the `.iwa` suffix, which is a zip archive,
    /// not a document.
    pub(crate) fn open(bytes: &[u8]) -> Result<Package, Error> {
        let eocd = find_eocd(bytes)?;
        let total = read_u16(bytes, eocd + 10)?;
        let cd_size = read_u32(bytes, eocd + 12)? as u64;
        let cd_offset = read_u32(bytes, eocd + 16)? as usize;
        if total == u16::MAX || cd_size == u64::from(u32::MAX) || cd_offset == u32::MAX as usize {
            return Err(Guard::Zip64.into());
        }
        let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut budget = MAX_TOTAL;
        let mut names: HashSet<String> = HashSet::new();
        let mut local_offsets: HashSet<u32> = HashSet::new();
        let mut pos = cd_offset;
        for _ in 0..total {
            // The declared entry total must describe the directory the
            // record sizes below: walking the stated entries has to
            // consume exactly the stated bytes. An understated total
            // would leave trailing entries — index parts holding whole
            // tables — unread inside an `Ok` document; all 49 measured
            // documents state their directory exactly, so a disagreement
            // is corruption and the honest answer is a refusal.
            if pos >= cd_offset + cd_size as usize {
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

            // Read the entry's bytes only where the reader has a proven use
            // for them: the `.iwa` parts. Previews and metadata plists sit in
            // the same container but carry no cell content; their method is
            // still gated above, their payload is not needed.
            // The index of this format is the set of `.iwa` parts under
            // `Index/` — every measured document keeps every object part
            // there (`Index/…` and `Index/Tables/…`), and a zip whose parts
            // sit elsewhere is an archive, not a document. The rule and the
            // `NoIndexParts` message now say the same thing.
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
                charge(&mut budget, size as u64)?;
                let data = local_data(bytes, local_offset as usize, name.clone(), size)?;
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
        if pos != cd_offset + cd_size as usize {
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
        charge(&mut self.budget, used)
    }
}

/// Charges `used` bytes against a remaining budget, refusing on crossing.
fn charge(budget: &mut u64, used: u64) -> Result<(), Error> {
    match budget.checked_sub(used) {
        Some(rest) => {
            *budget = rest;
            Ok(())
        }
        None => Err(Guard::BudgetExceeded { limit: MAX_TOTAL }.into()),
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
fn local_data(bytes: &[u8], offset: usize, name: String, len: usize) -> Result<Vec<u8>, Error> {
    let short = || Error::from(FormatError::LocalHeaderTruncated { name: name.clone(), offset });
    if offset.checked_add(30).is_none_or(|end| end > bytes.len()) || read_u32(bytes, offset)? != 0x0403_4b50 {
        return Err(short());
    }
    let name_len = read_u16(bytes, offset + 26)? as usize;
    let extra_len = read_u16(bytes, offset + 28)? as usize;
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
        // The same .iwa bytes outside Index/ is still not an index: the
        // rule the NoIndexParts message states.
        let bytes = zip_of(&[Item::stored("Documents/Document.iwa", b"\x00\x00\x00\x00")]);
        assert!(matches!(Package::open(&bytes), Err(Error::Guard(Guard::NoIndexParts))));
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
        // And one byte below the remaining room still fits.
        package.charge(MAX_TOTAL - 4 - 1).expect("the room that remains fits");
    }
}
