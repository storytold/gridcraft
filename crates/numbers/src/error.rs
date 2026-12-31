//! The crate's error types: three classes, kept apart deliberately.
//!
//! * [`Refusal`] — a cell's bytes are well formed but hold something the
//!   behaviour specification does not prove we can reproduce exactly (a
//!   formula cell, a duration cell, an error cell, …). A refusal never comes
//!   with a substituted or partially decoded value; it reports what was
//!   found. Refusals are per cell: the caller already holds the address.
//! * [`Guard`] — a refusal of a fact the reader will not interpret: the
//!   package, a part, or a table's layout (a compressed entry, a row of an
//!   unproven storage version, a tile that is missing). A guard carries a
//!   [`Location`] naming the table, tile and row where the fact is known,
//!   and the resource bound it enforced. Most guards refuse the whole
//!   document — an open that returns `Err(Guard)` yielded nothing. Some
//!   address one lookup: [`Guard::NoTileFor`] and the column guard refuse
//!   that address alone, the document stays open and every other address
//!   stays readable (`every_remaining_guard_refuses_from_built_bytes`
//!   proves it: the same table answers `Err(NoTileFor)` for row 0 and
//!   reads row 256). Callers must not treat an address or
//!   sheet-enumeration guard as an open failure.
//! * [`FormatError`] — the bytes are not a package this reader can walk at
//!   all: bad zip, bad chunk framing, a truncated record, two objects making
//!   contradictory claims. Corruption, not interpretation.

use std::fmt;

/// The crate's error type: a [`FormatError`] (bytes that break the proven
/// layout), a [`Refusal`] (cell content the specification does not prove), or
/// a [`Guard`] (a fact the reader will not interpret, with its location).
/// A guard is not automatically an open failure: guards reached through
/// `Table::cell` or `Document::sheets` refuse that one lookup while the
/// opened document and its other addresses stay usable — see [`Guard`].
/// Match on it, or take one arm with [`Error::refusal`] / [`Error::guard`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Refusal(#[from] Refusal),
    #[error(transparent)]
    Guard(#[from] Guard),
    #[error(transparent)]
    Format(#[from] FormatError),
}

impl Error {
    /// The per-cell semantic gate behind this error, if it is one.
    pub fn refusal(&self) -> Option<&Refusal> {
        match self {
            Error::Refusal(refusal) => Some(refusal),
            Error::Guard(_) | Error::Format(_) => None,
        }
    }

    /// The gate behind this error, if it is one. Not every guard failed
    /// an open: the address and enumeration guards (`NoTileFor`,
    /// `ColumnBeyondTable`, `SheetsUnproven`) refuse a single lookup on a
    /// document that opened and stays readable elsewhere.
    pub fn guard(&self) -> Option<&Guard> {
        match self {
            Error::Guard(guard) => Some(guard),
            Error::Refusal(_) | Error::Format(_) => None,
        }
    }
}

/// Where in a document a [`Guard`] found the fact it refuses. The numbers are
/// the object identifiers the file itself stores; the parts a fact does not
/// know are `None` rather than guessed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Location {
    /// The table object's identifier, where the fact sits under a table.
    pub table: Option<u64>,
    /// The tile object's identifier, where the fact sits under a tile.
    pub tile: Option<u64>,
    /// The table row address, where the fact sits at a row.
    pub row: Option<u32>,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts: Vec<String> = Vec::new();
        if let Some(table) = self.table {
            parts.push(format!("table {table}"));
        }
        if let Some(tile) = self.tile {
            parts.push(format!("tile {tile}"));
        }
        if let Some(row) = self.row {
            parts.push(format!("row {row}"));
        }
        if parts.is_empty() { write!(f, "the package") } else { write!(f, "{}", parts.join(", ")) }
    }
}

/// A fact about the package, a part, or a table's layout that the reader
/// will not interpret, with the [`Location`] where the fact is known. Most
/// guards refuse the whole document; the address and enumeration guards
/// (`NoTileFor`, `ColumnBeyondTable`, `SheetsUnproven`) refuse only the
/// lookup that reached them, and the document stays open and readable at
/// every other address. Match on this to tell the user which feature a
/// document uses or which bound a hostile file crossed.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Guard {
    // Container: the specification proves the container only in its stored,
    // unencrypted, no-data-descriptor form.
    #[error("zip entry {name} uses compression method {method:#04x}; this format stores every entry (method 0)")]
    CompressedEntry { name: String, method: u16 },
    #[error("zip entry {name} is encrypted, a container feature this reader holds no reading for")]
    EncryptedEntry { name: String },
    #[error("zip entry {name} carries a data descriptor, which the specification does not cover")]
    DataDescriptor { name: String },
    #[error("the package uses zip64, which the specification does not cover")]
    Zip64,
    #[error("the archive names {name} twice, so its content is ambiguous")]
    DuplicateEntryName { name: String },
    #[error("zip entry {name} shares its local header with another entry, which this reader refuses instead of copying the same bytes twice")]
    AliasedLocalOffset { name: String },
    #[error("the package holds no part under Index/ with the .iwa suffix, so it is a zip archive rather than a document of this format")]
    NoIndexParts,
    #[error("the package's index parts hold no objects at all; even the empty-table document measured here carries 555, so this shape is unproven")]
    IndexEmpty,
    #[error("the package would need more than the {limit} bytes of working memory this reader allows, so it is refused as a resource attack")]
    BudgetExceeded { limit: u64 },

    // Object streams: the types whose grammar this reader trusts must carry a
    // version the measurement corpus has actually shown.
    #[error("object type {object} identifier {identifier} carries no version entry; every measured table, tile and data list declares one")]
    VersionMissing { object: u64, identifier: u64 },
    #[error(
        "the object {object} with identifier {identifier} carries the unmeasured version {version}; only versions seen in our own documents are read"
    )]
    VersionUnproven { object: u64, identifier: u64, version: String },

    // Rows and tables: rows are proven only in their version-5, 16-bit-slot
    // form within a 256-column ceiling, and a cell address is proven only
    // inside a tile the table names.
    #[error("{at} declares {found} rows per tile; the specification proves only 256")]
    RowsPerTile { at: Location, found: u64 },
    #[error("{at} {}",
        match .declared {
            Some(found) => format!("declares storage version {found}; only version 5 is proven"),
            None => "declares no storage version; only version 5 is proven".to_string(),
        }
    )]
    StorageVersion { at: Location, declared: Option<u64> },
    #[error(
        "{at} stores its column slots in the length-delimited field 8 form, the shape a wide offset array would take, which the specification does not prove"
    )]
    WideOffsetTable { at: Location },
    #[error("{at} {}",
        match .declared {
            Some(found) => format!("declares its column slots with field 8 value {found} on the {wire} wire type"),
            None => format!("carries its column-slot field 8 on the {wire} wire type, which holds no varint value"),
        }
        + "; only an absent field 8, and the varint 1 of the one measured wide-row file, are proven"
    )]
    OffsetUnit { at: Location, declared: Option<u64>, wire: &'static str },
    #[error("{at} declares no column count; every measured table states one, and the rows' slot arrays are sized from it")]
    ColumnsMissing { at: Location },
    #[error("{at} declares {columns} columns, past the 256-column maximum every measured table stays inside")]
    SlotTableTooWide { at: Location, columns: u64 },
    #[error(
        "{at} carries {found} column slots in its offset array; every row of this table holds {expected} slots — the larger of the table's declared column count and the 255-slot floor — so the row and the table disagree"
    )]
    SlotCountsDiffer { at: Location, expected: usize, found: usize },
    #[error("{at} names tile ordinal {ordinal}, whose rows would pass the highest addressable row")]
    TileOrdinalTooHigh { at: Location, ordinal: u64 },
    #[error(
        "{at} repeats a tile reference at ordinal {ordinal} naming tile object {tile}; every measured table names each ordinal and each tile once"
    )]
    TileRefRepeated { at: Location, ordinal: u64, tile: u64 },
    #[error("{at} points ordinal {ordinal} at tile object {tile}, which the package does not hold")]
    TileMissing { at: Location, ordinal: u64, tile: u64 },
    #[error("{at} names shared string list {list}, but the package holds no data list object with that identifier")]
    DataListMissing { at: Location, list: u64 },
    /// One address is refused, not the document: the table opened and
    /// every row its tiles do cover still reads (the guard's own test
    /// reads row 256 beside this refusal of row 0).
    #[error("{at} holds no tile covering that row, so its content is unknown rather than empty")]
    NoTileFor { at: Location },
    #[error("{at} covers {columns} columns, so column {requested} lies outside the table")]
    ColumnBeyondTable { at: Location, requested: u16, columns: usize },

    /// The whole sheet model is unproven: which object is a sheet, how sheets
    /// map to tables, sheet names and order. A caller that asks for sheets
    /// gets this, never an empty list passed off as success.
    #[error("sheets cannot be enumerated: the specification proves no sheet object, sheet name, or sheet-to-table mapping")]
    SheetsUnproven,
}

/// Well-formed cell content this reader refuses to read as a value, because
/// the specification does not prove the byte grammar behind it. Match on this
/// to tell the user which feature a cell uses; a refusal never arrives with a
/// value.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Refusal {
    #[error(
        "the cell holds a computed (formula) value (kind {kind:#04x}, flags {flag:#04x}, formula entry {}); \
         the cached value's bytes depend on the unproven result type, so no value is returned",
        entry.map_or_else(|| "unknown".to_string(), |e| e.to_string())
    )]
    FormulaCell {
        /// The cell record's kind byte (0, 2, 3, 5, …).
        kind: u8,
        /// The flags byte that marks the cell computed (a typed cell carries the same byte without bit 1).
        flag: u8,
        /// The formula-list entry number the cell names, where the record is long enough to carry it.
        entry: Option<u32>,
    },
    #[error(
        "the cell matches a measured currency footprint (kind {kind:#04x}{}); currency has three different byte footprints and no byte is proven to carry the symbol, so no value is returned",
        marker.map_or_else(String::new, |(at, value)| format!(", where byte {at} of this record reads {value:#04x}"))
    )]
    CurrencyCell {
        /// The cell record's kind byte: one currency footprint is kind 10, one rides on kind 2.
        kind: u8,
        /// The marker byte and its value that put the record into a currency footprint, where the footprint is not the kind alone.
        marker: Option<(u8, u8)>,
    },
    #[error(
        "the cell carries byte {at} = {value:#04x}, a header byte the specification ties to no meaning; the same bytes are a sterling currency cell and the static zero the application stores for a formula it dropped at import, so no value is returned"
    )]
    UnprovenHeaderByte {
        /// The record offset of the byte that could not be attributed.
        at: u8,
        /// Its value.
        value: u8,
    },
    #[error("the cell stores an error value (kind 8); the errors the application produces are byte-identical, only the bound formula entry names which one — {}",
        entry.map_or_else(|| "no entry number is stored".to_string(), |e| format!("entry {e} is stored")))]
    ErrorCell {
        /// The formula entry number the record carries at offset 12, where the record is long enough to hold it.
        entry: Option<u32>,
    },
    #[error(
        "the cell is a duration cell (kind 7): raw seconds with no epoch, a different kind and space from the kind-5 epoch dates; the reading gate holds duration cells out, so no value is returned"
    )]
    DurationCell,
    #[error(
        "the cell has kind byte {kind:#04x}, outside the proven list (0 empty, 2 number, 3 text, 5 date/time, 7 duration, 8 error, 10 the kind-10 currency footprint)"
    )]
    UnknownKind { kind: u8 },
    #[error(
        "the cell's decimal128 number uses the `110`/`111` continuation form (combination bits {combo:#05b}); no measured value in our documents uses that form and its field positions are unproven, so no value is returned"
    )]
    ContinuationFormNumber {
        /// The three combination bits at position 126 to 124.
        combo: u8,
    },
    #[error(
        "the cell's decimal128 coefficient ({coefficient}) is past the largest value a decimal128 can legitimately hold, so the number is refused"
    )]
    NonCanonicalNumber { coefficient: u128 },
    #[error("the cell's date/time value ({seconds} seconds since 2001-01-01) is not finite, outside the proven finite grammar")]
    SpecialDate { seconds: f64 },
    #[error("the text cell names string index {index}, which the table's shared string list does not hold")]
    StringIndexMissing { index: u32 },
    #[error("the table holds no shared string list reference, so its text cells cannot be resolved")]
    StringListMissing,
}

/// Bytes this reader cannot walk: a package that diverges from the proven
/// container, framing, or record layout at some offset it reports. These are
/// corruption or a foreign file, not a feature gate — see [`Guard`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum FormatError {
    #[error("not a zip package: no end-of-central-directory record in the last {searched} bytes")]
    NotZip { searched: usize },
    /// The end record's entry total and its directory size do not describe
    /// the same directory: the stated entries consumed a different number
    /// of bytes than the record declares. Every measured document states
    /// its directory exactly, so a disagreement is corruption — and an
    /// understated total would silently drop the trailing entries, whole
    /// index parts with them.
    #[error(
        "the end-of-central-directory record declares {total} entries in {declared} directory bytes, but reading those entries consumed {consumed} bytes — the total and the directory disagree"
    )]
    CentralDirectorySizeMismatch {
        /// The entry count the end record states.
        total: u16,
        /// The directory size the end record states.
        declared: u64,
        /// The bytes the entries actually consumed.
        consumed: u64,
    },
    /// The directory's declared range is not the directory the end record
    /// closes: the stated bytes do not end where the end-of-central-directory
    /// record begins. A range ending early leaves entries outside it unread —
    /// an index part, and the tables in it, vanish from an `Ok` document.
    /// The sum is computed with checked addition, so a range that cannot be
    /// represented on a 32-bit target reports this error rather than
    /// overflowing.
    #[error(
        "the central directory declares {size} bytes from byte {offset}, but the end-of-central-directory record begins at byte {eocd} — the declared range does not end exactly where the record begins"
    )]
    CentralDirectoryRange {
        /// The offset the end record declares for the directory.
        offset: usize,
        /// The size the end record declares for the directory.
        size: u64,
        /// Where the end-of-central-directory record actually begins.
        eocd: usize,
    },
    /// A central-directory entry claims room inside the directory as its
    /// extra field or comment. All 1,734 central entries of the 40
    /// application-written documents carry neither, and so do the 2,130
    /// entries of the whole sweep, and either one, sized up, lets
    /// an entry swallow the next entry's header while every total the
    /// walk checks still adds up — so the swallowed entry, an index part
    /// with a table in it, never opens.
    #[error(
        "central directory entry {name} declares {extra} bytes of extra field and {comment} bytes of comment inside the directory, which the measured layout carries neither and which could hide the next entry"
    )]
    CentralDirectoryEntryTail {
        /// The entry's archive name.
        name: String,
        /// The extra-field length the entry declares.
        extra: u16,
        /// The comment length the entry declares.
        comment: u16,
    },
    /// The directory does not begin where the measured layout begins it:
    /// with the entry whose local header is the file's first four bytes.
    /// Bytes before a later start are an entry the walk never reads — a
    /// self-extracting stub, or an entry the walk is told to skip.
    ///
    /// Reached only from `Package::open`, so it stops the open: the document
    /// yields nothing.
    #[error(
        "the first central-directory entry names its local header at byte {offset}, but the measured layout opens the file with that header at byte 0 — bytes before the declared start hold an entry the walk would never read"
    )]
    CentralDirectoryStart {
        /// The local offset the first entry declares.
        offset: u32,
    },
    /// A central-directory entry opens its name with `Index/` but does
    /// not close it with the `.iwa` suffix. Measured across the 40
    /// application-written documents (1,734 entries): no entry starts `Index/`
    /// without the suffix, and no entry of the whole sweep's 2,130 does — the
    /// two always travel together. A name split apart is a flipped byte in
    /// the name that used to select an index part; read past in silence,
    /// it drops a table and still answers `Ok`.
    #[error("central-directory entry {name} opens Index/ without the .iwa suffix the measured layout joins to every part under it")]
    IndexNameWithoutIwa {
        /// The entry's archive name.
        name: String,
    },
    /// The mirror image: a name closes with `.iwa` outside `Index/`.
    /// The measured set is the same — no entry ends `.iwa` outside the
    /// index — and the same silent loss follows: the part is skipped.
    #[error("central-directory entry {name} closes .iwa outside Index/, where the measured layout keeps every object part")]
    IwaNameOutsideIndex {
        /// The entry's archive name.
        name: String,
    },
    /// A local file header lacks the zip `PK\x03\x04` signature: the bytes
    /// at that offset are not a local header at all.
    #[error("byte {offset} of zip entry {name} is not a local file header: the signature is missing")]
    LocalHeaderSignature {
        /// The central entry's archive name.
        name: String,
        /// The offset the central entry named.
        offset: usize,
    },
    /// The local record a central entry names does not start where the
    /// records before it ended: the local-entry region `[0, cd_offset)`
    /// holds a record no entry lists (a gap), or the entry starts again
    /// inside a record already covered (an overlap). The unlisted record is
    /// an index part, and the tables inside it, that the walk never reads.
    /// Measured: all 40 application-written documents list their entries in
    /// local order and cover the region exactly, every record once, no gap and
    /// no overlap (40 of 40, 1,734 entries), and the same holds over all 49
    /// files in the sweep (49 of 49, 2,130 entries), so a disagreement is
    /// corruption.
    ///
    /// Reached only from `Package::open`, so it stops the open: the document
    /// yields nothing.
    #[error(
        "central-directory entry {entry} names its local header at byte {declared_at}, but the records before it end at byte {expected} — the region between holds a local record this entry does not cover"
    )]
    LocalRegionGap {
        /// The entry whose local header broke the coverage.
        entry: String,
        /// The local header offset that entry declares.
        declared_at: usize,
        /// The byte where the records before it ended.
        expected: usize,
    },
    /// The walk read every entry the directory lists and the local records
    /// still stop short of the directory's start: `{covered_end}` bytes are
    /// covered, `{expected}` are needed. The bytes between are a local
    /// record no entry lists — an index part the walk never reads, and the
    /// tables inside it. The same measurement as [`FormatError::LocalRegionGap`]:
    /// all 40 application-written documents reach the directory exactly, and so
    /// does every file in the sweep.
    ///
    /// Reached only from `Package::open`, so it stops the open: the document
    /// yields nothing. Both fields are byte positions the file itself
    /// declares — where the records stopped, and where they had to reach.
    #[error(
        "the local records cover {covered_end} bytes of the region before the central directory at byte {expected}, which is where they had to reach — the bytes between hold a local record no entry lists"
    )]
    LocalRegionStopsShort {
        /// The byte where the covered local records stop.
        covered_end: usize,
        /// The byte they had to reach: the directory's declared start.
        expected: usize,
    },
    /// The local file header a central entry names does not agree with the
    /// entry that named it: the stored name bytes differ, or either
    /// declared size does. All 1,734 entries of the 40 application-written
    /// documents agree on both halves, and so do the sweep's 2,130. A disagreement lets one entry's bytes be
    /// served under another entry's name — the hidden part answers as a
    /// table no one declared.
    #[error("the local header at byte {offset} does not agree with central-directory entry {name}: {detail}")]
    LocalHeaderMismatch {
        /// The central entry's archive name.
        name: String,
        /// The local header's offset.
        offset: usize,
        /// Which half disagrees.
        detail: String,
    },
    #[error("the zip central directory is truncated at offset {offset}")]
    CentralDirectoryTruncated { offset: usize },
    #[error("the zip central directory holds an entry with an unknown signature at offset {offset}")]
    CentralDirectorySignature { offset: usize },
    #[error("the zip central directory holds an entry name that is not valid UTF-8 at offset {offset}")]
    NameNotUtf8 { offset: usize },
    #[error("a zip extra field is truncated at offset {offset}")]
    ExtraFieldTruncated { offset: usize },
    #[error("zip entry {name} has a truncated local header at offset {offset}")]
    LocalHeaderTruncated { name: String, offset: usize },
    /// A local file header declares an extra field the measured layout does
    /// not use — and the reader measures that entry's payload through it,
    /// because the payload starts at `30 + name_len + extra_len`. The field is
    /// therefore a second size the entry declares for itself, and the same
    /// hiding place the central one was in
    /// [`FormatError::CentralDirectoryEntryTail`]: made as wide as the record
    /// that follows, it lets one entry's span swallow a whole local record
    /// that no directory entry lists, while every other gate still passes.
    ///
    /// Measured over the 2,130 entries of all 49 files in the corpus: 1,854
    /// entries declare no local extra field and 276 declare exactly one
    /// 20-byte zip64 record — id 0x0001 with a declared size of 16 — and no
    /// other length and no other record id appears anywhere, in the 40
    /// application-written documents or in the 9 files our own tools rebuilt
    /// or duplicated. So the rule is "absent, or exactly that record", not
    /// "absent": 47 of the 49 files carry the record. The field is never
    /// parsed and accepted record by record, because one well-formed record
    /// can be declared as wide as the entry it hides.
    ///
    /// What that record is: id 0x0001 is the zip64 extended information extra
    /// field, and its 16-byte payload is two 8-byte little-endian sizes. The
    /// payload is not a fixed pattern — the corpus holds 88 distinct payloads
    /// over the 276 occurrences — but in all 276 the two values equal that
    /// entry's own declared uncompressed and compressed size. No entry in the
    /// corpus declares `0xFFFFFFFF` in either size or in its local header
    /// offset, and a zip64 record is consulted only in place of a 32-bit field
    /// holding that sentinel. So the payload changes nothing this reader
    /// measures: it repeats a size the entry already states. The central
    /// directory carries no such record anywhere (0 of the 2,130 entries), and
    /// a central entry that declared id 0x0001 still refuses as
    /// [`Guard::Zip64`], because there those bytes would be the size, not an
    /// echo of one.
    ///
    /// Reached only from `Package::open`, so it stops the open: the document
    /// yields nothing.
    #[error(
        "zip entry {name} declares a local extra field of {extra} bytes at offset {offset}, whose first record is {} — neither absent nor the measured 20-byte zip64 record (id 0x0001, declaring 16 bytes)",
        local_extra_record(*header_id, *record_len)
    )]
    LocalEntryExtra {
        /// The entry whose local header declares the field.
        name: String,
        /// The offset of that local header.
        offset: usize,
        /// The extra-field length the local header declares.
        extra: u16,
        /// The header id of the first record inside the field, or `None` when
        /// the declared field holds no complete four-byte record header: a
        /// field of one, two or three bytes, or one whose header bytes are not
        /// in the file. Nothing is reported then, because the file declares
        /// nothing — the bytes after a short field belong to the name or the
        /// payload, and reading four of them would invent a record.
        header_id: Option<u16>,
        /// The payload size that first record declares, or `None` under the
        /// same condition as `header_id` above.
        record_len: Option<u16>,
    },
    /// The one local extra-field record this reader accepts is the zip64
    /// extended information record, and its 16-byte payload is a pair of
    /// 64-bit sizes: the entry's uncompressed size, then its compressed size.
    /// The entry declares the same two sizes in its 32-bit fields, so the
    /// record states a size the entry already states. Measured over all 276
    /// occurrences in the 49 files: the record's uncompressed value equals the
    /// entry's declared uncompressed size and its compressed value equals the
    /// entry's declared compressed size in 276 of 276, and disagrees in none —
    /// 240 of those agreements are in the 1,734 entries of the
    /// application-written documents. So a record that states other numbers is
    /// a second, contradictory size for the same entry, and the reader reports
    /// both pairs as the file declares them rather than choosing one.
    ///
    /// The one shape where the zip64 layout expects the record to carry a size
    /// the 32-bit field cannot hold is an entry declaring `0xFFFFFFFF`. No
    /// entry in the corpus does (0 of 2,130), and such an entry is not made
    /// valid by the record: this comparison is skipped for it, so the record is
    /// never read as a correction, and the entry refuses later in the open — on
    /// the payload its own declared size asks for and the file does not hold.
    ///
    /// This is the record-side twin of [`FormatError::StoredSizeMismatch`],
    /// which is the entry's own two size fields disagreeing.
    ///
    /// Reached only from `Package::open`, so it stops the open: the document
    /// yields nothing.
    #[error(
        "zip entry {name} declares {entry_uncompressed} uncompressed and {entry_compressed} compressed bytes, while its local zip64 record at offset {offset} declares {record_uncompressed} and {record_compressed} — the record carries no size the entry does not already state"
    )]
    LocalZip64SizeMismatch {
        /// The entry whose record disagrees with it.
        name: String,
        /// Where the record sits, which is what the message quotes: the local
        /// header's offset plus its 30-byte fixed part and the entry's name
        /// length. Not the local header's own start — that is the offset
        /// [`FormatError::LocalHeaderMismatch`] and
        /// [`FormatError::LocalEntryExtra`] report.
        offset: usize,
        /// The uncompressed size the entry declares in its 32-bit field.
        entry_uncompressed: u32,
        /// The compressed size the entry declares in its 32-bit field.
        entry_compressed: u32,
        /// The first 64-bit value in the record's payload.
        record_uncompressed: u64,
        /// The second 64-bit value in the record's payload.
        record_compressed: u64,
    },
    /// A stored entry declares its size twice, compressed and uncompressed,
    /// and for a stored entry both are the same number. The reader measures
    /// an entry's payload range and its place in the local region with the
    /// uncompressed size, so a wider claim reaches over the record that
    /// follows it. Measured: no application-written document has an entry
    /// where the two differ (0 of 40 documents, 1,734 entries, every one
    /// stored), for any entry, index part or not, and no file in the sweep
    /// does (0 of 2,130 entries).
    ///
    /// Reached only from `Package::open`, so it stops the open: the document
    /// yields nothing.
    #[error("zip entry {name} does not declare the same size compressed and uncompressed, impossible for a stored entry")]
    StoredSizeMismatch { name: String },
    #[error("zip entry {name} fails its CRC-32 check: stored {expected:#010x}, computed {actual:#010x}")]
    CrcMismatch { name: String, expected: u32, actual: u32 },
    #[error("an IWA part holds {have} bytes, not reaching byte {want} that its chunk framing asks for")]
    EntryTruncated { want: usize, have: usize },
    #[error("too large for one package part: an entry declares {declared} bytes, past the {limit}-byte limit")]
    PartTooLarge { declared: u64, limit: u64 },
    #[error("an IWA chunk starts with tag {tag:#04x} in {part}; every chunk of this format carries the 00 tag")]
    ChunkTag { part: String, tag: u8 },
    #[error("the Snappy block at chunk offset {offset} is invalid: {detail}")]
    Snappy { offset: usize, detail: String },
    #[error("the object stream framing breaks at byte {offset}: {detail}")]
    Framing { offset: usize, detail: String },
    #[error("two objects share identifier {identifier} with different payloads, so the package contradicts itself")]
    DuplicateObject { identifier: u64 },
    #[error("the {object} object {identifier} payload is invalid: {detail}")]
    ObjectPayload { object: String, identifier: u64, detail: String },
    #[error("a tile row record is invalid: {detail}")]
    RowRecord { detail: String },
    #[error("a cell record in the row buffer is invalid: {detail}")]
    CellRecord { detail: String },
}

/// The record clause of [`FormatError::LocalEntryExtra`]: what the declared
/// field holds, or the honest statement that it holds no record header.
fn local_extra_record(header_id: Option<u16>, record_len: Option<u16>) -> String {
    match (header_id, record_len) {
        (Some(id), Some(len)) => format!("id 0x{id:04x} declaring {len} bytes"),
        _ => "no record header at all".to_string(),
    }
}
