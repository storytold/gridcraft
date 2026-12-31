//! Assembling the object stream into the public document model.
//!
//! The mapping follows the specification's proven object types: table objects
//! (6001) own tiles through ordered references (§6c: "the owning tile"),
//! tiles (6002) hold row records in field 5 (§3), each row names its cells by
//! byte offset in its column index array (§3: field 6 the buffer, field 7 the
//! 16-bit slots, `0xFFFF` for "no cell here"), and text cells resolve through
//! the table's shared string list (§3b, the reference our fixtures show in
//! the table's field 4). A tile covers `rows_per_tile` rows (§3: "256 row
//! records"), so a table row's address is `ordinal × 256 + row index` — the
//! row math §6c measured when it found `123` in tile 907952 at row index 45,
//! the spreadsheet's row 301.
//!
//! Every structural fact a caller must not misread is a [`Guard`] naming its
//! [`crate::error::Location`]: rows are sized from the table's declared
//! column count by the measured rule `max(255, columns)` — 255 is the sheet
//! floor, not the column count — tile ordinals stop below the highest
//! addressable row, and a row of an unproven storage version or
//! length-delimited field-8 form refuses with its table, tile and row.
//!
//! The slots' unit is decided per row by test, never by assumption: the slot
//! values are tried as direct byte offsets and as four-byte word indexes,
//! and the interpretation is accepted only when every filled slot lands on
//! a `05 <kind>` record start and the last record fits the buffer end. One
//! file's rows carry four-byte-word slot values (and, in that file only, a
//! field-8 varint `1` beside them — a measured co-occurrence with no proven
//! rule, so it chooses nothing); 43 documents read directly. Column count
//! and version triples must not choose the unit either, because the sizing
//! rule alone would mis-size `A.numbers`. A writer's stance (§17): emit
//! `max(255, columns)` two-byte slots of direct byte offsets with `0xFFFF`
//! gaps and no field 8 — the pattern of 43 documents — and reproduce the
//! word-unit shape only byte-for-byte identical to the one file that shows
//! it, refusing any deviation.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use crate::container::Package;
use crate::error::{Error, FormatError, Guard, Location};
use crate::stream::{self, Field, TYPE_DATA_LIST, TYPE_TABLE, TYPE_TILE};
use crate::value::{Cell, StringList, decode_record};

/// The rows one tile covers. §3 proves every tile holds 256 row records, and
/// our fixtures' table records state 256; a table that declares otherwise is
/// a layout we hold no proven reading for.
const ROWS_PER_TILE: u64 = 256;
/// The "no cell here" mark of the field-7 column index array.
const NO_CELL: u16 = 0xFFFF;
/// The widest declared column count a table may carry (§15: the largest
/// column count the application produced, wider than the 255-slot floor).
const MAX_COLUMNS: u64 = 256;
/// The sheet-width floor of every row's slot array (§17: every row of every
/// measured document holds `max(255, columns)` slots whatever the declared
/// column count).
const SLOT_FLOOR: usize = 255;
/// The highest tile ordinal whose rows stay inside a `u32` row address:
/// `ordinal × 256` must not pass `u32::MAX`.
const MAX_ORDINAL: u64 = u32::MAX as u64 / ROWS_PER_TILE;

/// A `.numbers` document that passed every gate. Holds tables; sheets are
/// [`Guard::SheetsUnproven`] until a sheet grammar is proven.
#[derive(Debug)]
pub struct Document {
    tables: Vec<Table>,
}

/// Per-document caches that make a shared object cost one parse: a tile is
/// keyed by its identity and the row rule its referrers demand, a data
/// list by its identity. Tables reaching the same entry share one `Arc`.
#[derive(Debug, Default)]
struct TableCaches {
    tiles: std::collections::BTreeMap<(u64, usize), Arc<Tile>>,
    lists: std::collections::BTreeMap<u64, Arc<StringList>>,
}

/// A sheet: named only so [`Document::sheets`] has a type to refuse with.
/// The specification proves no sheet object, name, or sheet-to-table mapping
/// (§7.1), so no `Sheet` is ever constructed and no empty list is passed off
/// as a sheet model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheet {
    _unconstructable: (),
}

/// One table object (type 6001) and the tiles it references.
#[derive(Debug)]
pub struct Table {
    identifier: u64,
    rows_per_tile: u64,
    /// (ordinal, tile) pairs in ordinal order, ascending, ordinals
    /// distinct. The ordinal belongs to this table's reference, not to the
    /// tile object: two tables may reach one shared tile at different
    /// ordinals, and the `Arc` is what keeps the tile paid for once.
    tiles: Vec<(u64, Arc<Tile>)>,
    strings: Option<Arc<StringList>>,
    used_rows: u64,
    /// The table object's own declared column count (field 7). The row slot
    /// arrays are wider — the `max(255, columns)` floor — but cells past the
    /// declared count are not part of the table.
    columns: usize,
}

/// One tile object (type 6002) parsed once: rows keyed by their in-tile
/// index. Ordinals and absolute rows belong to the referring table, so a
/// tile parse reports its location by object identity, never by an absolute
/// row it cannot know.
#[derive(Debug)]
struct Tile {
    rows: BTreeMap<u32, StoredRow>,
}

/// One stored row: its cell buffer and the column index array that walks it.
/// What one stored row costs beyond the bytes its buffer and slot offsets
/// hold: the `StoredRow` pair, its two allocation headers and the `BTreeMap`
/// node — charged when the row is kept, so a tile's retained memory is
/// bounded by what the package budget saw.
const ROW_RETENTION_OVERHEAD: usize = 64;

/// What one retained cell tail costs beyond the slots it holds: the same
/// one-allocation charge the crate already applies to every retained
/// allocation (`ROW_RETENTION_OVERHEAD`, `ENTRY_RETENTION_OVERHEAD`) —
/// the `Box<[u32]>` header and the allocator's rounding. Charged at the
/// row parse, once, never at the lookup.
const CELL_TAIL_RETENTION_OVERHEAD: usize = 64;
/// What one `Table` costs beyond the tiles and string list it shares: the
/// struct, its vectors' headers and their amortized growth — charged the
/// same way.
const TABLE_RETENTION_OVERHEAD: usize = 128;

#[derive(Debug)]
struct StoredRow {
    buffer: Vec<u8>,
    /// Byte offsets into `buffer`, or `NO_CELL`. Field-8 rows state these in
    /// 4-byte words, so a scaled slot can exceed a `u16`.
    offsets: Vec<u32>,
}

/// Indexes one object payload by identifier: an identical repeat is the same
/// object seen again, a differing payload under a known identifier is a
/// contradiction that refuses.
fn index_object<'a>(map: &mut BTreeMap<u64, &'a Vec<u8>>, identifier: u64, payload: &'a Vec<u8>) -> Result<(), Error> {
    match map.get(&identifier) {
        Some(seen) if *seen == payload => {}
        Some(_) => return Err(FormatError::DuplicateObject { identifier }.into()),
        None => {
            map.insert(identifier, payload);
        }
    }
    Ok(())
}

/// The version gate for a trusted object. Measured across all 49 files in the
/// sweep and their 3,831 rows (1,427 of those rows in the 40
/// application-written documents, the rest in files our tools rebuilt from
/// them): every 6001, 6002 and 6005 carries a version entry — none is absent,
/// in either class. So a walked object must declare one, and it must be a version the
/// measurement corpus actually showed; either failure refuses by name.
fn check_version(object: &stream::Object) -> Result<(), Error> {
    let Some(version) = &object.version else {
        return Err(Guard::VersionMissing { object: object.type_number, identifier: object.identifier }.into());
    };
    if !stream::version_measured(object.type_number, version) {
        // The field's length is file-controlled; the refusal quotes at
        // most 32 bytes, so one hostile object cannot make the reader
        // allocate per byte it was told to print.
        const QUOTED: usize = 32;
        let hex: Vec<String> = version.iter().take(QUOTED).map(|b| format!("{b:02x}")).collect();
        let version_text = if version.len() > QUOTED { format!("{} … ({} bytes)", hex.join(" "), version.len()) } else { hex.join(" ") };
        return Err(Guard::VersionUnproven { object: object.type_number, identifier: object.identifier, version: version_text }.into());
    }
    Ok(())
}

impl Document {
    /// The crate's whole reader, kept off the public surface so
    /// [`read_numbers`] is the single entry point.
    pub(crate) fn open(bytes: &[u8]) -> Result<Document, Error> {
        let mut package = Package::open(bytes)?;
        let (objects, saw_object) = stream::read_objects(&mut package)?;
        // The same budget that paid for the package's bytes and the
        // retained payloads pays for everything assemble and the table,
        // tile and string-list parsers keep: rows, slot arrays, decoded
        // lists, reference vectors and the cell tails the rows retain.
        // Nothing retained escapes the budget.
        assemble(objects, saw_object, &mut |used| package.charge(used as u64))
    }
}

/// Builds the document from the objects the container yielded, and the flag
/// that says whether the index held any object at all. The index of a real
/// package always carries objects — the zero-table `J1.numbers` still
/// holds hundreds of them, none of which the reader keeps — so an
/// object-less index is a shape no measured document shows and refuses by
/// name, while a housekeeping-only index opens with zero tables.
fn assemble(objects: Vec<stream::Object>, saw_object: bool, charge: &mut dyn FnMut(usize) -> Result<(), Error>) -> Result<Document, Error> {
    {
        // Index the object types this reader uses, each by identifier. A
        // package may name the same object twice with identical payloads
        // (saves re-enclose objects; the ViewState dump shows it); that is
        // one object. The same identifier with different payloads is a
        // contradiction — two truths about one cell path — and refuses.
        // Trusted types also pass the version gate here.
        let mut tiles_by_id: BTreeMap<u64, &Vec<u8>> = BTreeMap::new();
        let mut lists_by_id: BTreeMap<u64, &Vec<u8>> = BTreeMap::new();
        let mut table_payloads: BTreeMap<u64, &Vec<u8>> = BTreeMap::new();
        let index = index_object;
        for object in &objects {
            match object.type_number {
                TYPE_TILE => {
                    check_version(object)?;
                    index(&mut tiles_by_id, object.identifier, &object.payload)?;
                }
                TYPE_DATA_LIST => {
                    check_version(object)?;
                    index(&mut lists_by_id, object.identifier, &object.payload)?;
                }
                TYPE_TABLE => {
                    check_version(object)?;
                    index(&mut table_payloads, object.identifier, &object.payload)?;
                }
                // Every other object type is outside this reader's scope:
                // stylesheets, the document part, view state, formula token
                // streams, and the housekeeping the specification names.
                // They stay unread, which is safe because a cell's proven
                // value bytes never pass through them.
                _ => {}
            }
        }

        // The empty-index guard reads the flag, not the retained vector:
        // housekeeping envelopes prove the index is populated even though
        // the reader keeps nothing of them — `J1.numbers` measures this,
        // hundreds of objects, no tables, and opens.
        if !saw_object {
            return Err(Guard::IndexEmpty.into());
        }
        let mut caches = TableCaches::default();
        let mut tables = Vec::new();
        for (identifier, payload) in table_payloads {
            tables.push(Table::parse(identifier, payload, &tiles_by_id, &lists_by_id, &mut caches, &mut *charge)?);
        }
        Ok(Document { tables })
    }
}

impl Document {
    /// The document's tables, in object-identifier order.
    pub fn tables(&self) -> &[Table] {
        &self.tables
    }

    /// The document's sheets: always [`Guard::SheetsUnproven`]. Which object
    /// is a sheet, how sheets map onto tables, and where sheet names live are
    /// all unproven (§7.1); an empty list would claim the document has no
    /// sheets, which the specification never showed.
    pub fn sheets(&self) -> Result<Vec<Sheet>, Error> {
        Err(Guard::SheetsUnproven.into())
    }
}

impl Table {
    fn parse(
        identifier: u64,
        payload: &[u8],
        tiles_by_id: &BTreeMap<u64, &Vec<u8>>,
        lists_by_id: &BTreeMap<u64, &Vec<u8>>,
        caches: &mut TableCaches,
        charge: &mut dyn FnMut(usize) -> Result<(), Error>,
    ) -> Result<Table, Error> {
        let bad = |detail: String| Error::from(FormatError::ObjectPayload { object: "table".to_string(), identifier, detail });
        let here = || Location { table: Some(identifier), tile: None, row: None };
        // The specification's fixtures wire the tiles through the table
        // object's field 4 (§6c: the table holds its tile references; our
        // dumps show entries of the form {ordinal, reference-to-tile-id}).
        // Fields the specification does not describe — a table name,
        // dimensions, header buckets, column lists — are skipped here and not
        // exposed, because none of them is a cell path and none is proven.
        let mut rows_per_tile: Option<u64> = None;
        let mut tile_refs: Vec<(u64, u64)> = Vec::new();
        let mut list_ref: Option<u64> = None;

        let mut layout: Option<&[u8]> = None;
        let mut declared_columns: Option<u64> = None;
        for item in stream::fields(payload, "table") {
            let (number, value) = item.map_err(bad)?;
            match (number, &value) {
                (4, Field::Bytes(b)) => stream::set_once_bytes(&mut layout, b, 4).map_err(bad)?,
                (7, Field::Varint(v)) => stream::set_once_u64(&mut declared_columns, *v, 7).map_err(bad)?,
                (4, other) => return Err(bad(format!("table field 4 arrives on the {} wire type; length-delimited expected", other.wire_name()))),
                (7, other) => return Err(bad(format!("table field 7 arrives on the {} wire type; varint expected", other.wire_name()))),
                _ => {}
            }
        }
        // §17: every measured table states its column count (A: 3, G1: 7,
        // WIDE: 256) and every row's slot array is max(255, columns) slots.
        // The count gates `cell`; the array length gates the rows.
        let declared_columns = declared_columns.ok_or(Guard::ColumnsMissing { at: here() })?;
        if declared_columns > MAX_COLUMNS {
            return Err(Guard::SlotTableTooWide { at: here(), columns: declared_columns }.into());
        }
        let expected_slots = SLOT_FLOOR.max(usize::try_from(declared_columns).unwrap_or(usize::MAX));
        if let Some(layout) = layout {
            // Field 3 is set-once like every other known field: two tile
            // containers contradict, they do not accumulate.
            let mut container_once: Option<&[u8]> = None;
            let mut list_ref_once: Option<&[u8]> = None;
            for item in stream::fields(layout, "table layout") {
                let (number, value) = item.map_err(bad)?;
                match (number, &value) {
                    (3, Field::Bytes(b)) => stream::set_once_bytes(&mut container_once, b, 3).map_err(bad)?,
                    (4, Field::Bytes(b)) => stream::set_once_bytes(&mut list_ref_once, b, 4).map_err(bad)?,
                    (3 | 4, other) => {
                        return Err(bad(format!(
                            "table layout field {number} arrives on the {} wire type; length-delimited expected",
                            other.wire_name()
                        )));
                    }
                    _ => {}
                }
            }
            if let Some(container) = container_once {
                // The tile container: repeated field 1 entries
                // `{ ordinal, { tile identifier } }` and field 2, the
                // rows one tile covers. Shape from our own fixtures:
                // A's container reads {0 → 904547, 1 → 907952, 256};
                // L_amp's holds one entry and 256.
                for item in stream::fields(container, "tile container") {
                    let (g, v) = item.map_err(bad)?;
                    match (g, &v) {
                        (2, Field::Varint(v)) => stream::set_once_u64(&mut rows_per_tile, *v, 2).map_err(bad)?,
                        (1, Field::Bytes(entry)) => {
                            let mut ordinal: Option<u64> = None;
                            let mut tile_id: Option<u64> = None;
                            for item in stream::fields(entry, "tile ref") {
                                let (h, w) = item.map_err(bad)?;
                                match (h, &w) {
                                    (1, Field::Varint(v)) => stream::set_once_u64(&mut ordinal, *v, 1).map_err(bad)?,
                                    (2, Field::Bytes(inner)) => {
                                        for item in stream::fields(inner, "tile ref id") {
                                            let (i, x) = item.map_err(bad)?;
                                            match (i, &x) {
                                                (1, Field::Varint(v)) => stream::set_once_u64(&mut tile_id, *v, 1).map_err(bad)?,
                                                (1, other) => {
                                                    return Err(bad(format!(
                                                        "tile reference identifier arrives on the {} wire type; varint expected",
                                                        other.wire_name()
                                                    )));
                                                }
                                                _ => {}
                                            }
                                        }
                                    }
                                    (1, other) => {
                                        return Err(bad(format!(
                                            "tile reference field 1 arrives on the {} wire type; varint expected",
                                            other.wire_name()
                                        )));
                                    }
                                    (2, other) => {
                                        return Err(bad(format!(
                                            "tile reference field 2 arrives on the {} wire type; length-delimited expected",
                                            other.wire_name()
                                        )));
                                    }
                                    _ => {}
                                }
                            }
                            match (ordinal, tile_id) {
                                (Some(ordinal), Some(tile_id)) => {
                                    // The reference vector exists in memory before any gate reads it; charge each entry as it arrives.
                                    charge(16)?;
                                    tile_refs.push((ordinal, tile_id));
                                }
                                _ => return Err(bad("a tile reference lacks its ordinal or identifier".to_string())),
                            }
                        }
                        // Known field numbers reach here only on the
                        // wrong wire type; unknown numbers skip.
                        (1, other) => {
                            return Err(bad(format!(
                                "tile container field 1 arrives on the {} wire type; length-delimited expected",
                                other.wire_name()
                            )));
                        }
                        (2, other) => {
                            return Err(bad(format!("tile container field 2 arrives on the {} wire type; varint expected", other.wire_name())));
                        }
                        _ => {}
                    }
                }
            }
            if let Some(entry) = list_ref_once {
                for item in stream::fields(entry, "data list ref") {
                    let (g, v) = item.map_err(bad)?;
                    match (g, &v) {
                        (1, Field::Varint(v)) => stream::set_once_u64(&mut list_ref, *v, 1).map_err(bad)?,
                        (1, other) => {
                            return Err(bad(format!("data list reference arrives on the {} wire type; varint expected", other.wire_name())));
                        }
                        _ => {}
                    }
                }
            }
        }
        let rows_per_tile = rows_per_tile.unwrap_or(ROWS_PER_TILE);
        if rows_per_tile != ROWS_PER_TILE {
            return Err(Guard::RowsPerTile { at: here(), found: rows_per_tile }.into());
        }

        // Ordinals and identifiers must each name one thing: the row math and
        // the object index both key on them, and two claims about one slot
        // are a file lying about its layout.
        tile_refs.sort();
        let mut seen_ordinals: HashSet<u64> = HashSet::new();
        let mut seen_tile_ids: HashSet<u64> = HashSet::new();
        for (ordinal, tile_id) in &tile_refs {
            if ordinal > &MAX_ORDINAL {
                return Err(Guard::TileOrdinalTooHigh { at: here(), ordinal: *ordinal }.into());
            }
            // The two `HashSet`s remember every reference through the rest
            // of the parse — roughly 32 bytes per entry once buckets and
            // load factor are counted — so each reference charges them as
            // it is recorded.
            charge(32)?;
            if !seen_ordinals.insert(*ordinal) || !seen_tile_ids.insert(*tile_id) {
                return Err(Guard::TileRefRepeated { at: here(), ordinal: *ordinal, tile: *tile_id }.into());
            }
        }
        // A tile referenced by several tables is parsed once: the cache is
        // keyed by the tile's identity and the row rule its referrers
        // demand, and every table reaching the entry shares the same `Arc`.
        // Without this, N tables over one fat tile cost N full parses and N
        // buffer copies — a four-hundred-kilobyte package can then exhaust
        // a machine, which is the defect this shape exists to forbid.
        let mut tiles = Vec::new();
        for (ordinal, tile_id) in tile_refs {
            let at = Location { table: Some(identifier), tile: Some(tile_id), row: None };
            let payload = tiles_by_id.get(&tile_id).ok_or(Guard::TileMissing { at, ordinal, tile: tile_id })?;
            let key = (tile_id, expected_slots);
            let tile = match caches.tiles.get(&key) {
                Some(tile) => Arc::clone(tile),
                None => {
                    let parsed = Arc::new(Tile::parse(tile_id, payload, expected_slots, identifier, &mut *charge)?);
                    caches.tiles.insert(key, Arc::clone(&parsed));
                    parsed
                }
            };
            tiles.push((ordinal, tile));
        }

        let strings = match list_ref {
            Some(list_id) => match caches.lists.get(&list_id) {
                Some(list) => Some(Arc::clone(list)),
                None => {
                    let payload = lists_by_id.get(&list_id).ok_or(Guard::DataListMissing { at: here(), list: list_id })?;
                    let parsed = Arc::new(StringList::parse(list_id, payload, &mut *charge)?);
                    caches.lists.insert(list_id, Arc::clone(&parsed));
                    Some(parsed)
                }
            },
            None => None,
        };

        let columns = usize::try_from(declared_columns).unwrap_or(usize::MAX);
        // `used_rows` is exactly one past the highest stored row, at every
        // edge: the ordinal gate bounds a row index by `u32::MAX`, so the
        // largest possible value is `MAX_ORDINAL × 256 + 255 + 1 = 2^32`,
        // which `u64` states without saturation. The top-edge row is a
        // fixture-free test below.
        let mut used_rows = 0u64;
        for (ordinal, tile) in &tiles {
            for index in tile.rows.keys() {
                let end = ordinal * ROWS_PER_TILE + u64::from(*index) + 1;
                used_rows = used_rows.max(end);
            }
        }
        charge(TABLE_RETENTION_OVERHEAD + tiles.len() * 40)?;
        Ok(Table { identifier, rows_per_tile, tiles, strings, used_rows, columns })
    }

    /// The table object's package-wide identifier.
    pub fn identifier(&self) -> u64 {
        self.identifier
    }

    /// One past the highest row this table stores. Rows below it without a
    /// record read [`crate::CellValue::Empty`], the §6c behaviour for absent
    /// rows.
    pub fn used_rows(&self) -> u64 {
        self.used_rows
    }

    /// The table object's declared column count (field 7: `A.numbers`
    /// declares 3, WIDE_256col declares 256). Every row's slot array is
    /// longer — `max(255, columns)` slots, the sheet floor — but
    /// [`Table::cell`] addresses exactly the declared columns.
    pub fn columns(&self) -> u32 {
        self.columns as u32
    }

    /// The cell at `(row, column)`, 0-based. Reads as
    /// [`crate::CellValue::Empty`] where the row or the column is simply not
    /// stored — the proven meaning of "no row record" (§6c) and of the
    /// `0xFFFF` slot (§3) — and refuses with a typed [`Guard`] where the
    /// address leaves the table, or a [`crate::Refusal`] where a cell stores
    /// something this reader may not interpret. Columns at or past the
    /// table's declared count are outside the table even though every row's
    /// slot array reaches the 255-slot sheet floor.
    pub fn cell(&self, row: u32, column: u16) -> Result<Cell, Error> {
        let ordinal = u64::from(row) / self.rows_per_tile;
        let index = (u64::from(row) % self.rows_per_tile) as u32;
        let Ok(at) = self.tiles.binary_search_by(|(stored, _)| stored.cmp(&ordinal)) else {
            return Err(Guard::NoTileFor { at: Location { table: Some(self.identifier), tile: None, row: Some(row) } }.into());
        };
        let (_, tile) = &self.tiles[at];
        if usize::from(column) >= self.columns {
            return Err(Guard::ColumnBeyondTable {
                at: Location { table: Some(self.identifier), tile: None, row: Some(row) },
                requested: column,
                columns: self.columns,
            }
            .into());
        }
        let Some(stored) = tile.rows.get(&index) else {
            return Ok(Cell::empty());
        };
        let Some(offset) = stored.offsets.get(usize::from(column)) else {
            // The uniform-slot-count gate sizes `columns` from this row's own
            // array, so a column inside the table always has a slot here.
            return Ok(Cell::empty());
        };
        if *offset == u32::from(NO_CELL) {
            return Ok(Cell::empty());
        }
        // Records are packed back to back in ascending order (the row gate
        // proved both), so the next filled slot is this record's end.
        let start = *offset as usize;
        let end = stored.offsets[usize::from(column) + 1..]
            .iter()
            .find(|next| **next != u32::from(NO_CELL))
            .map_or(stored.buffer.len(), |next| *next as usize);
        let record = stored.buffer.get(start..end).unwrap_or_default();
        decode_record(record, 0, self.strings.as_deref())
    }

    /// Every stored cell, with its address and its read outcome. Cells that
    /// refuse appear as `Err` items at their address; no cell is skipped, so
    /// a caller sweeping the table cannot miss a formula or a currency cell.
    pub fn cells(&self) -> impl Iterator<Item = (u32, u16, Result<Cell, Error>)> + '_ {
        let strings = self.strings.as_deref();
        let columns = self.columns;
        let table = self.identifier;
        self.tiles.iter().flat_map(move |(ordinal, tile)| {
            tile.rows.iter().flat_map(move |(index, stored)| {
                let row = u32::try_from(ordinal * ROWS_PER_TILE + u64::from(*index)).unwrap_or(u32::MAX);
                // Pair every filled slot with the next filled slot as its
                // record end, so each record is exactly its own bytes.
                let mut records: Vec<(u16, usize, usize)> = Vec::new();
                let mut previous: Option<(usize, usize)> = None;
                for (column, offset) in stored.offsets.iter().enumerate() {
                    if *offset == u32::from(NO_CELL) {
                        continue;
                    }
                    if let Some((previous, start)) = previous.take()
                        && let Ok(previous) = u16::try_from(previous)
                    {
                        records.push((previous, start, *offset as usize));
                    }
                    previous = Some((column, *offset as usize));
                }
                if let Some((last, start)) = previous
                    && let Ok(last) = u16::try_from(last)
                {
                    records.push((last, start, stored.buffer.len()));
                }
                records.into_iter().map(move |(column, start, end)| {
                    // The slot-table ceiling (256) keeps every column inside
                    // a `u16`; the `try_from` above keeps that total by
                    // construction rather than by a wrap the reader trusted.
                    if usize::from(column) >= columns {
                        let at = Location { table: Some(table), tile: None, row: Some(row) };
                        return (row, column, Err(Guard::ColumnBeyondTable { at, requested: column, columns }.into()));
                    }
                    let record = stored.buffer.get(start..end).unwrap_or_default();
                    (row, column, decode_record(record, 0, strings))
                })
            })
        })
    }
}

/// Settles the unit of a row's 16-bit slots by test (§17). The candidates
/// are direct byte offsets and four-byte word indexes. An interpretation
/// fits only when every filled slot (everything that is not `0xFFFF`) lands
/// on a `05 <kind>` record start inside the buffer, in ascending order, and
/// the last filled record has room to end at the buffer end: at least a
/// minimum-length record's worth of buffer remains after it, in whole u32
/// slots.
///
/// Measured over all 49 files in the sweep and their 3,831 rows: 3,803 rows
/// fit the direct reading only, 5 (all of `WIDE_256col.numbers`, an
/// application-written document) fit the word reading only, and 23 fit both
/// vacuously — each is a row with one filled slot,
/// value 0, where the readings agree. The population is uneven and that is
/// worth knowing: 1,427 rows carry application-written content, while 2,404
/// sit in files our tools rebuilt from the same 300-row `A` document and its
/// duplicate, so they repeat one document's rows rather than adding evidence.
/// So: if neither fits, the row is
/// corrupt input; if both fit with two or more filled slots and different
/// offsets, the row is refused naming both readings — a silent preference
/// would be a guess; when the readings agree (always the case for the 23
/// measured vacuous rows) the direct reading is taken — agreement is the
/// ONLY accepted both-fit state, at any number of filled slots, because a
/// single-slot disagreement is the same substituted-value failure the
/// multi-slot tie refuses. No co-occurring feature — field-8 varint,
/// column count, version triple — ever chooses the unit.
fn choose_unit(raw: &[u16], buffer: &[u8]) -> Result<Vec<u32>, String> {
    let direct = fit_slots(raw, buffer, 1);
    let word = fit_slots(raw, buffer, 4);
    match (direct, word) {
        (Err(direct), Err(word)) => {
            Err(format!("the row's slots fit neither as direct byte offsets ({direct}) nor as four-byte word indexes ({word})"))
        }
        (Ok(direct), Err(_)) => Ok(direct),
        (Err(_), Ok(word)) => Ok(word),
        (Ok(direct), Ok(word)) => {
            if direct == word {
                // The readings agree, as they do for all 23 measured
                // both-fit rows (one filled slot, value 0, offset 0 under
                // either reading). Agreement needs no preference; take the
                // direct reading. Any difference — even in a row with a
                // single filled slot — refuses below, because preferring
                // one reading over an agreeing-but-different other would
                // substitute a value the file did not settle.
                return Ok(direct);
            }
            let (column, (one, four)) = direct
                .iter()
                .zip(word.iter())
                .enumerate()
                .find(|(_, (one, four))| one != four)
                .map_or((0usize, (0u32, 0u32)), |(column, (one, four))| (column, (*one, *four)));
            Err(format!(
                "both slot readings fit this row with different results: column {column} reads as byte {one} directly and byte {four} in word units — refusing rather than choosing"
            ))
        }
    }
}

/// The shortest cell record in the measurement: every record, empty ones
/// included, runs at least this long, so a span shorter than this between
/// two declared starts cannot hold the record the earlier start names.
const MIN_RECORD_LENGTH: usize = 12;

/// One candidate unit: scale every filled slot value, then require record
/// starts, order, a whole record between every pair of starts, and room
/// for the last record. Returns the byte offsets, with `u32::from(NO_CELL)`
/// marks for the gaps.
fn fit_slots(raw: &[u16], buffer: &[u8], scale: u32) -> Result<Vec<u32>, String> {
    let mut offsets = Vec::with_capacity(raw.len());
    let mut previous: Option<usize> = None;
    let mut last: Option<usize> = None;
    for (column, &slot) in raw.iter().enumerate() {
        if slot == NO_CELL {
            offsets.push(u32::from(NO_CELL));
            continue;
        }
        let offset = usize::try_from(u32::from(slot) * scale).unwrap_or(usize::MAX);
        if offset >= buffer.len() {
            return Err(format!("slot {column} points at byte {offset} of the {}-byte buffer", buffer.len()));
        }
        if buffer[offset] != 0x05 {
            return Err(format!("slot {column} points at {:02x}, not a 05 record start", buffer[offset]));
        }
        if let Some(previous) = previous {
            if offset <= previous {
                return Err(format!("cell offsets do not ascend: byte {previous} then byte {offset}"));
            }
            // The record at `previous` ends where the next declared start
            // begins, so that span IS the record's length — a span below
            // the measured 12-byte minimum makes this reading structurally
            // impossible, not merely unlucky. This is the ONLY length
            // floor that eliminates a candidate: the round-five probes
            // proved that a kind-specific floor (16 text, 20 date, 28
            // number) reads a byte the other reading calls payload, and
            // eliminating a candidate on that byte can pick the wrong
            // unit silently — a substituted value, which no row rule may
            // produce. Kind length is the decoder's business, per cell,
            // where currency and formula records still refuse by name.
            if offset - previous < MIN_RECORD_LENGTH {
                return Err(format!(
                    "the record at byte {previous} has only {} bytes before byte {offset}, below the {MIN_RECORD_LENGTH}-byte minimum record length",
                    offset - previous
                ));
            }
        }
        previous = Some(offset);
        last = Some(offset);
        offsets.push(offset as u32);
    }
    if let Some(last) = last {
        let remaining = buffer.len() - last;
        if remaining < MIN_RECORD_LENGTH {
            return Err("the last record has no room for a minimum-length record".to_string());
        }
        if !remaining.is_multiple_of(4) {
            return Err(format!("the last record ends {remaining} bytes from the buffer end, mid-slot"));
        }
    }
    Ok(offsets)
}

impl Tile {
    /// Reads a tile object's rows: field 5 repeated (§3). Rows come out keyed
    /// by their in-tile index, after every proven row rule has been checked:
    /// the storage version must be 5, the slot array must hold exactly
    /// `expected_slots` (§17's `max(255, columns)` sizing rule), the
    /// length-delimited field-8 form (the shape a wide offset array would
    /// take) refuses, the slots must agree with the cell count, and the
    /// slots' unit is settled by [`choose_unit`] — by test, never by field 8
    /// or any other co-occurring feature.
    fn parse(
        identifier: u64,
        payload: &[u8],
        expected_slots: usize,
        table: u64,
        charge: &mut dyn FnMut(usize) -> Result<(), Error>,
    ) -> Result<Tile, Error> {
        let bad = |detail: String| Error::from(FormatError::RowRecord { detail });
        let mut rows: BTreeMap<u32, StoredRow> = BTreeMap::new();
        for item in stream::fields(payload, "tile") {
            let (number, value) = item.map_err(bad)?;
            // A row record is known only as field 5, length-delimited. On
            // any other wire type the field must refuse: dropping it would
            // silently serve `Empty` for a row the file declared.
            if number == 5 && !matches!(value, Field::Bytes(_)) {
                return Err(bad(format!("tile field 5 arrives on the {} wire type; length-delimited expected", value.wire_name())));
            }
            let (5, Field::Bytes(record)) = (number, &value) else { continue };
            let mut index: Option<u64> = None;
            let mut count: Option<u64> = None;
            let mut version: Option<u64> = None;
            let mut buffer: Option<&[u8]> = None;
            let mut offsets: Option<&[u8]> = None;
            let mut wide_slot_form = false;
            // Field 8, measured once in the lab: absent in 3,826 of 3,831
            // rows, varint `1` in the five rows of `WIDE_256col.numbers`,
            // nothing else, never another wire type. Absent and varint `1`
            // are accepted — and choose nothing; the slots' unit is settled
            // by `choose_unit` below, never by this field. Every other
            // value or type refuses by name, so an unmeasured combination
            // cannot be read silently.
            let mut field_eight: Option<u64> = None;
            let mut field_eight_wire: Option<&'static str> = None;
            for item in stream::fields(record, "row") {
                let (g, v) = item.map_err(bad)?;
                match (g, &v) {
                    (1, Field::Varint(v)) => stream::set_once_u64(&mut index, *v, 1).map_err(bad)?,
                    (2, Field::Varint(v)) => stream::set_once_u64(&mut count, *v, 2).map_err(bad)?,
                    (5, Field::Varint(v)) => stream::set_once_u64(&mut version, *v, 5).map_err(bad)?,
                    (6, Field::Bytes(v)) => stream::set_once_bytes(&mut buffer, v, 6).map_err(bad)?,
                    (7, Field::Bytes(v)) => stream::set_once_bytes(&mut offsets, v, 7).map_err(bad)?,
                    // The wide-offset shape to refuse is the length-
                    // delimited one: an offset array would arrive as bytes.
                    (8, Field::Bytes(_)) => wide_slot_form = true,
                    (8, Field::Varint(v)) => stream::set_once_u64(&mut field_eight, *v, 8).map_err(bad)?,
                    (8, Field::Fixed) => field_eight_wire = Some("fixed-64"),
                    (8, Field::Fixed4) => field_eight_wire = Some("fixed-32"),
                    // A known field number on an unexpected wire type is a
                    // contradiction about that field, not an unknown field:
                    // it refuses naming both, never falls to the skip arm.
                    (1 | 2 | 5, other) => {
                        return Err(bad(format!("row field {g} arrives on the {} wire type; varint expected", other.wire_name())));
                    }
                    (6 | 7, other) => {
                        return Err(bad(format!("row field {g} arrives on the {} wire type; length-delimited expected", other.wire_name())));
                    }
                    _ => {}
                }
            }
            let index = index.ok_or_else(|| bad("a row lacks its index".to_string()))?;
            let index = u32::try_from(index).map_err(|_| bad(format!("row index {index} is past the addressable range")))?;
            if u64::from(index) >= ROWS_PER_TILE {
                return Err(bad(format!("row index {index} reaches past the tile's {ROWS_PER_TILE} rows")));
            }
            // A shared tile cannot know its absolute row: the ordinal is
            // the referrer's, so guards locate by object identity.
            let at = Location { table: Some(table), tile: Some(identifier), row: None };
            if let Some(found) = field_eight
                && found != 1
            {
                return Err(Guard::OffsetUnit { at, declared: Some(found), wire: "varint" }.into());
            }
            if let Some(wire) = field_eight_wire {
                return Err(Guard::OffsetUnit { at, declared: None, wire }.into());
            }
            if wide_slot_form {
                return Err(Guard::WideOffsetTable { at }.into());
            }
            match version {
                None => return Err(Guard::StorageVersion { at, declared: None }.into()),
                Some(5) => {}
                Some(found) => return Err(Guard::StorageVersion { at, declared: Some(found) }.into()),
            }
            let buffer = buffer.ok_or_else(|| bad("a row carries no cell buffer".to_string()))?;
            let offsets = offsets.ok_or_else(|| bad("a row carries no column index array".to_string()))?;
            if !offsets.len().is_multiple_of(2) {
                return Err(bad("the column index array ends mid-slot".to_string()));
            }
            // The count gate reads the array's LENGTH, so an oversized
            // array refuses here, before any of its bytes are decoded
            // into slot values: a hostile 64 MiB field 7 must not buy a
            // 64 MiB `Vec` on its way to a refusal.
            let slot_count = offsets.len() / 2;
            if slot_count != expected_slots {
                return Err(Guard::SlotCountsDiffer { at, expected: expected_slots, found: slot_count }.into());
            }
            let raw_slots: Vec<u16> = offsets.as_chunks::<2>().0.iter().map(|w| u16::from_le_bytes(*w)).collect();
            let stored = raw_slots.iter().filter(|o| **o != NO_CELL).count() as u64;
            if count != Some(stored) {
                // An absent count field stays absent in the message: the row
                // declared nothing; it did not declare a huge number.
                let declared = count.map_or_else(|| "no cell count".to_string(), |c| c.to_string());
                return Err(bad(format!("the row declares {declared} but its offset array holds {stored} filled slots")));
            }
            let table_slots = choose_unit(&raw_slots, buffer).map_err(|detail| Error::from(FormatError::RowRecord { detail }))?;

            // The widest retention the file can produce, paid once here at
            // the row that keeps the cell buffer: every record's whole
            // slots past the 12-byte header, four bytes each, plus one
            // allocation charge per non-empty tail (round seven: the
            // charge lived at the lookup, so sweeping the same opened
            // document twice charged the same tails twice and the second
            // sweep refused with `BudgetExceeded` while nothing new was
            // kept). A cell that later refuses to decode never allocates
            // its tail, so this upper bound over-charges it and cannot
            // under-charge a kept one. No refund on drop: `Cell` is
            // public and cloneable, and a refund would under-count.
            let mut tail_retention = 0usize;
            // The record starts are the retained slot values — the byte
            // offsets the span gate in `fit_slots` checked, scaled by the
            // row's unit (word-unit rows store quarter-positions, and the
            // unscaled values would charge the wrong bytes: round eight).
            // The array is the row's own, not trimmed to any column
            // count; a `u32::from(NO_CELL)` mark per gap pays nothing.
            let mut starts: Vec<usize> = table_slots
                .iter()
                .filter(|&&offset| offset != u32::from(NO_CELL))
                .map(|&offset| usize::try_from(offset).unwrap_or(usize::MAX))
                .collect();
            starts.push(buffer.len());
            for pair in starts.windows(2) {
                let slots = pair[1].saturating_sub(pair[0]).saturating_sub(MIN_RECORD_LENGTH) / 4;
                if slots > 0 {
                    tail_retention += slots * 4 + CELL_TAIL_RETENTION_OVERHEAD;
                }
            }

            charge(buffer.len() + table_slots.len() * 4 + ROW_RETENTION_OVERHEAD + tail_retention)?;
            if rows.insert(index, StoredRow { buffer: buffer.to_vec(), offsets: table_slots }).is_some() {
                return Err(bad(format!("tile {identifier} stores row {index} twice")));
            }
        }
        Ok(Tile { rows })
    }
}

/// Reads a `.numbers` package, the crate's single entry point in the sibling
/// crates' style: it works on bytes already in hand, so it also runs under
/// WASM.
pub fn read_numbers(bytes: &[u8]) -> Result<Document, Error> {
    Document::open(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Refusal;
    use crate::value::CellValue;

    /// A buffer of `count` records, each `width` bytes, each starting with
    /// the `05 <kind>` header a row's slots must land on. The kind is text:
    /// every width here (24, 36) is at least a text record's 16-byte read.
    /// The byte this used to carry — 0x02, number — asked a 24-byte span to
    /// hold a 28-byte read, a record no file can hold; the kind byte is
    /// decoration for a slot-unit test, and it must at least name a kind
    /// the span can frame.
    fn packed(count: usize, width: usize) -> Vec<u8> {
        let mut buffer = Vec::new();
        for i in 0..count {
            let mut record = vec![0x05u8, crate::value::KIND_TEXT];
            record.resize(width, (i % 251) as u8 + 1);
            buffer.extend_from_slice(&record);
        }
        buffer
    }

    #[test]
    fn a_direct_byte_row_reads_directly() {
        // The `A.numbers` shape: three 24-byte records, slots 0, 24, 48.
        let buffer = packed(3, 24);
        let slots = [0u16, 24, 48, u16::MAX];
        let offsets = choose_unit(&slots, &buffer).expect("the direct reading fits");
        assert_eq!(&*offsets, &[0, 24, 48, u32::from(NO_CELL)]);
    }

    #[test]
    fn a_word_unit_row_is_recognised_by_its_test_not_by_field_8() {
        // The `WIDE_256col` shape: 36-byte records at word offsets 0, 9, 18.
        // The direct reading fails the very second slot's `05` test; the
        // x4 reading lands every slot on a record start with the last
        // record ending at the buffer end, so it is the one accepted.
        let buffer = packed(3, 36);
        let slots = [0u16, 9, 18];
        let offsets = choose_unit(&slots, &buffer).expect("the word reading fits");
        assert_eq!(&*offsets, &[0, 36, 72]);
        assert_eq!(usize::try_from(offsets[2]).unwrap() + 36, buffer.len(), "the last record ends at the buffer end");
    }

    #[test]
    fn a_row_where_neither_unit_fits_refuses() {
        // Slot 5 sits inside the first record for both readings.
        let buffer = packed(3, 24);
        let err = choose_unit(&[0u16, 5, 48], &buffer);
        let detail = err.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(detail.contains("fit neither as direct byte offsets") && detail.contains("nor as four-byte word indexes"), "{detail}");
        // A slot beyond the buffer for both readings also refuses.
        let err = choose_unit(&[0u16, 60_000], &buffer);
        assert!(err.is_err(), "past the buffer for both units");
        // A last record with no room to finish: the slot at the very last
        // byte passes the 05 test but no record fits after it.
        let mut tail = packed(2, 24);
        tail.push(0x05);
        assert!(choose_unit(&[0u16, 48], &tail).is_err(), "the last record has no room to end");
    }

    // ---- Fixture-free object gates (review round 3): the table, tile and
    // row rules proved on bytes built in this test, on a machine that holds
    // none of the `GRIDCRAFT_NUMBERS_*` files.

    fn varint_bytes(mut value: u64) -> Vec<u8> {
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
    fn vfield(number: u64, value: u64) -> Vec<u8> {
        let mut out = varint_bytes(number * 8);
        out.extend(varint_bytes(value));
        out
    }
    fn bfield(number: u64, body: &[u8]) -> Vec<u8> {
        let mut out = varint_bytes(number * 8 + 2);
        out.extend(varint_bytes(body.len() as u64));
        out.extend_from_slice(body);
        out
    }

    const TABLE_VERSION: &[u8] = &[0x03, 0x02, 0x0a];
    const TILE_VERSION: &[u8] = &[0x01, 0x00, 0x05];
    const TILE_ID: u64 = 500;
    const LIST_ID: u64 = 700;

    /// One empty cell record: kind 0, no computed flag, twelve bytes.
    fn empty_cell() -> Vec<u8> {
        let mut record = vec![0u8; 12];
        record[0] = 0x05;
        record
    }
    /// The sheet-floor slot array: one filled slot at 0, 254 `0xFFFF` gaps.
    fn slots_one_filled() -> Vec<u8> {
        let mut slots = vec![0xffu8; 510];
        slots[0] = 0;
        slots[1] = 0;
        slots
    }
    fn plain_row(index: u64) -> Vec<u8> {
        [vfield(1, index), vfield(2, 1), vfield(5, 5), bfield(6, &empty_cell()), bfield(7, &slots_one_filled())].concat()
    }
    fn tile_object(version: Option<&[u8]>, rows: &[Vec<u8>]) -> stream::Object {
        let mut payload = Vec::new();
        for record in rows {
            payload.extend(bfield(5, record));
        }
        stream::Object { identifier: TILE_ID, type_number: 6002, version: version.map(<[u8]>::to_vec), payload }
    }
    fn list_object() -> stream::Object {
        stream::Object { identifier: LIST_ID, type_number: 6005, version: Some(TILE_VERSION.to_vec()), payload: Vec::new() }
    }
    fn table_object(identifier: u64, ordinal: u64, columns: u64, version: Option<&[u8]>) -> stream::Object {
        let entry = bfield(1, &[vfield(1, ordinal), bfield(2, &vfield(1, TILE_ID))].concat());
        let mut container = entry;
        container.extend(vfield(2, 256));
        let mut layout = bfield(3, &container);
        layout.extend(bfield(4, &vfield(1, LIST_ID)));
        stream::Object {
            identifier,
            type_number: 6001,
            version: version.map(<[u8]>::to_vec),
            payload: [bfield(4, &layout), vfield(7, columns)].concat(),
        }
    }
    fn base_objects() -> Vec<stream::Object> {
        vec![tile_object(Some(TILE_VERSION), &[plain_row(0)]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))]
    }

    #[test]
    fn a_walked_object_without_a_version_entry_refuses_by_name() {
        // Measured: none of the 40 application-written documents has one, and
        // no file in the sweep does; the absent state is the unmeasured one, so
        // it refuses rather than reads.
        let mut objects = base_objects();
        objects[2].version = None;
        let err = assemble(objects, true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::VersionMissing { object: 6001, identifier: 900 }))), "{err:?}");
    }

    #[test]
    fn a_version_no_measured_document_carries_refuses() {
        let mut objects = base_objects();
        objects[0].version = Some(vec![9, 9]);
        let err = assemble(objects, true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::VersionUnproven { object: 6002, .. }))), "{err:?}");
    }

    #[test]
    fn a_row_of_an_unproven_storage_version_refuses_and_an_absent_count_names_itself() {
        let row = [vfield(1, 0), vfield(5, 7), vfield(2, 1), bfield(6, &empty_cell()), bfield(7, &slots_one_filled())].concat();
        let objects = vec![tile_object(Some(TILE_VERSION), &[row]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))];
        let err = assemble(objects, true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::StorageVersion { declared: Some(7), .. }))), "{err:?}");
        // A row that declares no cell count says so; the message never
        // prints a made-up huge number.
        let uncounted = [vfield(1, 0), vfield(5, 5), bfield(6, &empty_cell()), bfield(7, &slots_one_filled())].concat();
        let objects = vec![tile_object(Some(TILE_VERSION), &[uncounted]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))];
        let err = assemble(objects, true, &mut |_| Ok(())).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err.contains("no cell count"), "{err}");
        assert!(!err.contains("18446744073709551615"), "{err}");
    }

    #[test]
    fn a_field_declared_twice_with_different_values_refuses_never_last_wins() {
        // The reviewer's bypass: version 7 then version 5 used to read as
        // version 5. Now the contradiction itself is the refusal.
        let conflicting = [vfield(1, 0), vfield(5, 7), vfield(5, 5), vfield(2, 1), bfield(6, &empty_cell()), bfield(7, &slots_one_filled())].concat();
        let objects = vec![tile_object(Some(TILE_VERSION), &[conflicting]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))];
        let err = assemble(objects, true, &mut |_| Ok(())).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err.contains("field 5 is declared twice with different values: 7 then 5"), "{err}");
        // The same value stated twice is the same fact twice; it passes.
        let repeated = [vfield(1, 0), vfield(5, 5), vfield(5, 5), vfield(2, 1), bfield(6, &empty_cell()), bfield(7, &slots_one_filled())].concat();
        let objects = vec![tile_object(Some(TILE_VERSION), &[repeated]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))];
        let document = assemble(objects, true, &mut |_| Ok(())).expect("a repeated identical field is not a contradiction");
        assert_eq!(document.tables[0].cell(0, 0).unwrap().value, CellValue::Empty);
    }

    #[test]
    fn a_table_declaring_two_different_column_counts_refuses() {
        let entry = bfield(1, &[vfield(1, 0u64), bfield(2, &vfield(1, TILE_ID))].concat());
        let mut container = entry;
        container.extend(vfield(2, 256));
        let layout = bfield(3, &container);
        let doubled = stream::Object {
            identifier: 901,
            type_number: 6001,
            version: Some(TABLE_VERSION.to_vec()),
            payload: [bfield(4, &layout), vfield(7, 3), vfield(7, 5)].concat(),
        };
        let objects = vec![tile_object(Some(TILE_VERSION), &[plain_row(0)]), list_object(), doubled];
        let err = assemble(objects, true, &mut |_| Ok(())).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err.contains("field 7 is declared twice with different values: 3 then 5"), "{err}");
    }

    #[test]
    fn every_field_8_shape_outside_the_measurement_refuses_by_name() {
        // Length-delimited: the wide-array shape that must never be read.
        let wide = [vfield(1, 0), vfield(2, 1), vfield(5, 5), bfield(6, &empty_cell()), bfield(7, &slots_one_filled()), bfield(8, &[1])].concat();
        let err =
            assemble(vec![tile_object(Some(TILE_VERSION), &[wide]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))], true, &mut |_| {
                Ok(())
            })
            .err();
        assert!(matches!(err, Some(Error::Guard(Guard::WideOffsetTable { .. }))), "{err:?}");
        // Varint past the one measured value.
        let declared = [vfield(1, 0), vfield(2, 1), vfield(5, 5), bfield(6, &empty_cell()), bfield(7, &slots_one_filled()), vfield(8, 2)].concat();
        let err = assemble(
            vec![tile_object(Some(TILE_VERSION), &[declared]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))],
            true,
            &mut |_| Ok(()),
        )
        .err();
        assert!(matches!(err, Some(Error::Guard(Guard::OffsetUnit { declared: Some(2), wire: "varint", .. }))), "{err:?}");
        // Fixed wire types.
        let mut fixed = [vfield(1, 0), vfield(2, 1), vfield(5, 5), bfield(6, &empty_cell()), bfield(7, &slots_one_filled())].concat();
        fixed.push(0x41); // field 8, wire type 1
        fixed.extend([0u8; 8]);
        let err =
            assemble(vec![tile_object(Some(TILE_VERSION), &[fixed]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))], true, &mut |_| {
                Ok(())
            })
            .err();
        assert!(matches!(err, Some(Error::Guard(Guard::OffsetUnit { declared: None, wire: "fixed-64", .. }))), "{err:?}");
        // The measured varint 1 stays accepted (the WIDE shape): its row
        // reads, and the unit test below proves it chooses nothing.
        let measured = [vfield(1, 0), vfield(2, 1), vfield(5, 5), bfield(6, &empty_cell()), bfield(7, &slots_one_filled()), vfield(8, 1)].concat();
        let document = assemble(
            vec![tile_object(Some(TILE_VERSION), &[measured]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))],
            true,
            &mut |_| Ok(()),
        )
        .expect("varint 1 is measured");
        assert_eq!(document.tables[0].cell(0, 0).unwrap().value, CellValue::Empty);
    }

    #[test]
    fn unknown_and_duration_cells_refuse_at_their_address() {
        // The cell gates run without any fixture file: a record of kind 1
        // (outside the proven list) and of kind 7 (duration) refuse at
        // their address.
        for (kind, expect) in [(1u8, "unknown"), (7u8, "duration")] {
            let mut record = empty_cell();
            record[1] = kind;
            let row = [vfield(1, 0), vfield(2, 1), vfield(5, 5), bfield(6, &record), bfield(7, &slots_one_filled())].concat();
            let document = assemble(
                vec![tile_object(Some(TILE_VERSION), &[row]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))],
                true,
                &mut |_| Ok(()),
            )
            .expect("unproven cell bytes still frame");
            let cell = document.tables[0].cell(0, 0);
            if expect == "unknown" {
                assert!(matches!(cell, Err(Error::Refusal(Refusal::UnknownKind { kind: 1, .. }))), "{cell:?}");
            } else {
                assert!(matches!(cell, Err(Error::Refusal(Refusal::DurationCell))), "{cell:?}");
            }
        }
    }

    #[test]
    fn one_shared_tile_and_one_shared_list_cost_exactly_one_parse_each() {
        // The fan-out shape the reviewer measured: many small tables over
        // one tile. Three tables — two at ordinal 0, one at ordinal 1 —
        // reach the same tile and the same data list.
        let objects = vec![
            tile_object(Some(TILE_VERSION), &[plain_row(0)]),
            list_object(),
            table_object(900, 0, 3, Some(TABLE_VERSION)),
            table_object(901, 0, 3, Some(TABLE_VERSION)),
            table_object(902, 1, 3, Some(TABLE_VERSION)),
        ];
        let document = assemble(objects, true, &mut |_| Ok(())).expect("the fan-out document reads");
        assert_eq!(document.tables.len(), 3);
        // Pointer identity is the parse-once proof: every parse returns a
        // fresh `Arc`, so two tables holding the same allocation can only
        // mean the tile object was decoded once for all of them.
        assert!(Arc::ptr_eq(&document.tables[0].tiles[0].1, &document.tables[1].tiles[0].1), "the two tables share the one tile");
        assert!(Arc::ptr_eq(&document.tables[0].tiles[0].1, &document.tables[2].tiles[0].1), "the third table shares it too");
        assert!(
            Arc::ptr_eq(document.tables[0].strings.as_ref().unwrap(), document.tables[2].strings.as_ref().unwrap()),
            "the string list is shared too"
        );
        // The ordinal is the referrer's: table 902 reaches the shared tile
        // one tile down, and the shared rows read at absolute row 256.
        assert_eq!(document.tables[2].cell(256, 0).unwrap().value, CellValue::Empty);
        assert_eq!(document.tables[0].cell(0, 0).unwrap().value, CellValue::Empty);
    }

    #[test]
    fn an_index_holding_no_objects_refuses_as_unproven() {
        // The zero-table `J1.numbers` still holds 555 objects; an index
        // with nothing in it is a shape no measured document shows.
        let err = assemble(Vec::new(), false, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::IndexEmpty))), "{err:?}");
    }

    #[test]
    fn a_row_where_both_readings_fit_with_different_offsets_refuses() {
        // Slots 0 and 12 over a 60-byte buffer whose bytes 0, 12 and 48
        // all start records: the direct reading sees [0, 12], the word
        // reading [0, 48], and every span between starts holds a whole
        // record under BOTH readings — a genuine structural tie between
        // two valid candidates, which is refused and named. (The earlier
        // buffer for this test, slots [0, 4] over 36 bytes, is not a tie:
        // the four-byte direct span cannot hold a record, so only the
        // word reading is valid there — the span test below covers that.)
        let mut buffer = vec![0u8; 60];
        buffer[0] = 0x05;
        buffer[12] = 0x05;
        buffer[48] = 0x05;
        let slots = [0u16, 12];
        let err = choose_unit(&slots, &buffer);
        let detail = err.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(detail.contains("both slot readings fit") && detail.contains("refusing rather than choosing"), "{detail}");
    }

    #[test]
    fn a_vacuous_tie_takes_the_direct_reading_as_the_measured_rows_do() {
        // The census's 23 vacuous rows: one filled slot, value 0. Both
        // readings agree on offset 0, so agreement — not preference —
        // decides. (Same bytes as the single-slot test above; this one
        // pins the tie rule's measured basis.)
        let buffer = packed(1, 24);
        let offsets = choose_unit(&[0u16], &buffer).expect("the readings agree");
        assert_eq!(&*offsets, &[0]);
    }

    #[test]
    fn a_single_filled_slot_takes_the_direct_reading() {
        // One record at offset 0 passes both tests vacuously; the pattern of
        // 43 documents decides: direct byte offsets.
        let buffer = packed(1, 24);
        let offsets = choose_unit(&[0u16, u16::MAX], &buffer).expect("the direct reading fits");
        assert_eq!(&*offsets, &[0, u32::from(NO_CELL)]);
    }

    // ---- Round four: the reviewer's bypasses, each refused on built
    // bytes, and every remaining whole-document guard.

    /// field `number`, wire type 5, four-byte value — the fixed-32 shape
    /// that used to fall through the walkers' skip arms.
    fn f4field(number: u64, value: u32) -> Vec<u8> {
        let mut out = vec![(number * 8 + 5) as u8];
        out.extend(value.to_le_bytes());
        out
    }

    #[test]
    fn a_known_field_on_the_wrong_wire_type_refuses_never_falls_to_the_skip_arm() {
        // The reviewer's three triggers, one per level.
        let row = [vfield(1, 0), f4field(5, 7), vfield(5, 5), vfield(2, 1), bfield(6, &empty_cell()), bfield(7, &slots_one_filled())].concat();
        let err =
            assemble(vec![tile_object(Some(TILE_VERSION), &[row]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))], true, &mut |_| {
                Ok(())
            })
            .err();
        let detail = err.map(|e| e.to_string()).unwrap_or_default();
        assert!(detail.contains("row field 5 arrives on the fixed-32 wire type; varint expected"), "{detail}");

        let entry = bfield(1, &[vfield(1, 0u64), bfield(2, &vfield(1, TILE_ID))].concat());
        let mut container = entry;
        container.extend(vfield(2, 256));
        let layout = bfield(3, &container);
        let crossed = stream::Object {
            identifier: 901,
            type_number: 6001,
            version: Some(TABLE_VERSION.to_vec()),
            payload: [bfield(4, &layout), f4field(7, 9), vfield(7, 3)].concat(),
        };
        let err = assemble(vec![tile_object(Some(TILE_VERSION), &[plain_row(0)]), list_object(), crossed], true, &mut |_| Ok(())).err();
        let detail = err.map(|e| e.to_string()).unwrap_or_default();
        assert!(detail.contains("table field 7 arrives on the fixed-32 wire type"), "{detail}");

        // The rows-per-tile field on the fixed wire: refusing is the point —
        // silently substituting 256 would address rows with the wrong stride.
        let entry = bfield(1, &[vfield(1, 0u64), bfield(2, &vfield(1, TILE_ID))].concat());
        let mut container = entry;
        container.extend(f4field(2, 512));
        let layout = bfield(3, &container);
        let lying = stream::Object {
            identifier: 902,
            type_number: 6001,
            version: Some(TABLE_VERSION.to_vec()),
            payload: [bfield(4, &layout), vfield(7, 3)].concat(),
        };
        let err = assemble(vec![tile_object(Some(TILE_VERSION), &[plain_row(0)]), list_object(), lying], true, &mut |_| Ok(())).err();
        let detail = err.map(|e| e.to_string()).unwrap_or_default();
        assert!(detail.contains("tile container field 2 arrives on the fixed-32 wire type"), "{detail}");
    }

    #[test]
    fn a_tile_row_on_the_wrong_wire_type_refuses_instead_of_vanishing() {
        // The reviewer's reproduction: field 5 as fixed-32 used to fall
        // through the tile walker's skip arm, the declared row disappeared
        // and `cell(0, 0)` answered `Empty`. A declared row that arrives
        // malformed refuses; it cannot be un-declared by wire type.
        let lying_tile = stream::Object { identifier: TILE_ID, type_number: 6002, version: Some(TILE_VERSION.to_vec()), payload: f4field(5, 7) };
        let err = assemble(vec![lying_tile, list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))], true, &mut |_| Ok(())).err();
        let detail = err.map(|e| e.to_string()).unwrap_or_default();
        assert!(detail.contains("tile field 5 arrives on the fixed-32 wire type; length-delimited expected"), "{detail}");
        // And with a legal row stated after the bad field, the bad field
        // still refuses — no ordering of fields turns a lie into a skip.
        let mixed = stream::Object {
            identifier: TILE_ID,
            type_number: 6002,
            version: Some(TILE_VERSION.to_vec()),
            payload: [f4field(5, 7), bfield(5, &plain_row(0))].concat(),
        };
        let err = assemble(vec![mixed, list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))], true, &mut |_| Ok(())).err();
        let detail = err.map(|e| e.to_string()).unwrap_or_default();
        assert!(detail.contains("tile field 5 arrives on the fixed-32 wire type; length-delimited expected"), "{detail}");
    }

    #[test]
    fn an_absent_storage_version_refuses_as_absent_not_as_the_biggest_number() {
        let row = [vfield(1, 0), vfield(2, 1), bfield(6, &empty_cell()), bfield(7, &slots_one_filled())].concat();
        let err =
            assemble(vec![tile_object(Some(TILE_VERSION), &[row]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))], true, &mut |_| {
                Ok(())
            })
            .err();
        let detail = err.map(|e| e.to_string()).unwrap_or_default();
        assert!(detail.contains("declares no storage version"), "{detail}");
        assert!(!detail.contains("18446744073709551615"), "{detail}");
    }

    #[test]
    fn a_single_filled_slot_where_the_readings_disagree_refuses() {
        // The reviewer's trigger: slot value 4 over a buffer whose records
        // start at byte 4 (direct) and byte 16 (word). Both readings fit;
        // they disagree; agreement is the only accepted both-fit state, so
        // this refuses whatever the slot count is.
        let mut buffer = vec![0u8; 36];
        buffer[4] = 0x05;
        buffer[16] = 0x05;
        let err = choose_unit(&[4u16], &buffer);
        let detail = err.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(detail.contains("both slot readings fit") && detail.contains("refusing rather than choosing"), "{detail}");
    }

    #[test]
    fn a_layout_stating_its_tile_container_twice_refuses_or_reads_once_never_twice() {
        let entry = bfield(1, &[vfield(1, 0u64), bfield(2, &vfield(1, TILE_ID))].concat());
        let mut container = entry;
        container.extend(vfield(2, 256));
        // The same container stated twice: the same fact twice, walked once —
        // no duplicated tile references, no false `TileRefRepeated`.
        let doubled = stream::Object {
            identifier: 901,
            type_number: 6001,
            version: Some(TABLE_VERSION.to_vec()),
            payload: [bfield(4, &[bfield(3, &container), bfield(3, &container)].concat()), vfield(7, 3)].concat(),
        };
        let document = assemble(vec![tile_object(Some(TILE_VERSION), &[plain_row(0)]), list_object(), doubled], true, &mut |_| Ok(()))
            .expect("an identical repeat is not a contradiction");
        assert_eq!(document.tables[0].cells().count(), 1, "the container was walked once");
        // A different container stated second contradicts the first.
        let other_container = bfield(1, &[vfield(1, 7u64), bfield(2, &vfield(1, TILE_ID))].concat());
        let conflicting = stream::Object {
            identifier: 902,
            type_number: 6001,
            version: Some(TABLE_VERSION.to_vec()),
            payload: [bfield(4, &[bfield(3, &container), bfield(3, &other_container)].concat()), vfield(7, 3)].concat(),
        };
        let err = assemble(vec![tile_object(Some(TILE_VERSION), &[plain_row(0)]), list_object(), conflicting], true, &mut |_| Ok(())).err();
        let detail = err.map(|e| e.to_string()).unwrap_or_default();
        assert!(detail.contains("field 3 is declared twice with different payloads"), "{detail}");
    }

    #[test]
    fn every_remaining_guard_refuses_from_built_bytes() {
        // Each whole-document guard, on a machine with no fixture file.
        let tile = |rows: Vec<Vec<u8>>| tile_object(Some(TILE_VERSION), &rows);
        let table_with = |layout: Vec<u8>, columns: u64| stream::Object {
            identifier: 900,
            type_number: 6001,
            version: Some(TABLE_VERSION.to_vec()),
            payload: [bfield(4, &layout), vfield(7, columns)].concat(),
        };
        let container_of = |entries: &[(u64, u64)], rows_per_tile: u64| {
            let mut c = Vec::new();
            for (ordinal, tile_id) in entries {
                c.extend(bfield(1, &[vfield(1, *ordinal), bfield(2, &vfield(1, *tile_id))].concat()));
            }
            c.extend(vfield(2, rows_per_tile));
            c
        };

        let layout = bfield(3, &container_of(&[(0, TILE_ID)], 128));
        let err = assemble(vec![tile(vec![plain_row(0)]), list_object(), table_with(layout, 3)], true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::RowsPerTile { found: 128, .. }))), "{err:?}");

        let no_columns = stream::Object {
            identifier: 900,
            type_number: 6001,
            version: Some(TABLE_VERSION.to_vec()),
            payload: bfield(4, &bfield(3, &container_of(&[(0, TILE_ID)], 256))),
        };
        let err = assemble(vec![tile(vec![plain_row(0)]), list_object(), no_columns], true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::ColumnsMissing { .. }))), "{err:?}");

        let layout = bfield(3, &container_of(&[(0, TILE_ID)], 256));
        let err = assemble(vec![tile(vec![plain_row(0)]), list_object(), table_with(layout, 257)], true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::SlotTableTooWide { columns: 257, .. }))), "{err:?}");

        // A row whose slot array is 256 slots long in a table sized at 255.
        let mut long_slots = vec![0xffu8; 512];
        long_slots[0] = 0;
        long_slots[1] = 0;
        let long_row = [vfield(1, 0), vfield(2, 1), vfield(5, 5), bfield(6, &empty_cell()), bfield(7, &long_slots)].concat();
        let layout = bfield(3, &container_of(&[(0, TILE_ID)], 256));
        let err = assemble(vec![tile(vec![long_row]), list_object(), table_with(layout, 3)], true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::SlotCountsDiffer { expected: 255, found: 256, .. }))), "{err:?}");

        let layout = bfield(3, &container_of(&[(1u64 << 24, TILE_ID)], 256));
        let err = assemble(vec![tile(vec![plain_row(0)]), list_object(), table_with(layout, 3)], true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::TileOrdinalTooHigh { .. }))), "{err:?}");

        let layout = bfield(3, &container_of(&[(0, TILE_ID), (0, TILE_ID)], 256));
        let err = assemble(vec![tile(vec![plain_row(0)]), list_object(), table_with(layout, 3)], true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::TileRefRepeated { ordinal: 0, tile: TILE_ID, .. }))), "{err:?}");

        let layout = bfield(3, &container_of(&[(0, 999)], 256));
        let err = assemble(vec![tile(vec![plain_row(0)]), list_object(), table_with(layout, 3)], true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::TileMissing { ordinal: 0, tile: 999, .. }))), "{err:?}");

        let layout = [bfield(3, &container_of(&[(0, TILE_ID)], 256)), bfield(4, &vfield(1, 999))].concat();
        let err = assemble(vec![tile(vec![plain_row(0)]), list_object(), table_with(layout, 3)], true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Guard(Guard::DataListMissing { list: 999, .. }))), "{err:?}");

        // Two objects with one identifier and different payloads.
        let layout = bfield(3, &container_of(&[(0, TILE_ID)], 256));
        let first = table_with(layout.clone(), 3);
        let mut second = table_with(layout, 3);
        second.payload.extend(vfield(9, 1));
        let err = assemble(vec![tile(vec![plain_row(0)]), list_object(), first, second], true, &mut |_| Ok(())).err();
        assert!(matches!(err, Some(Error::Format(FormatError::DuplicateObject { identifier: 900 }))), "{err:?}");

        // No tile covers the addressed row: ordinal 1 exists, ordinal 0 does not.
        let layout = bfield(3, &container_of(&[(1, TILE_ID)], 256));
        let document = assemble(vec![tile(vec![plain_row(0)]), list_object(), table_with(layout, 3)], true, &mut |_| Ok(()))
            .expect("a table without the first tile still frames");
        let cell = document.tables[0].cell(0, 0);
        assert!(matches!(cell, Err(Error::Guard(Guard::NoTileFor { .. }))), "{cell:?}");
        // And the same row one tile down reads, proving the guard is the
        // address, not the document.
        assert_eq!(document.tables[0].cell(256, 0).unwrap().value, CellValue::Empty);
    }

    #[test]
    fn used_rows_reports_exactly_one_past_the_topmost_addressable_row() {
        // The edge the u32 form used to saturate: the highest ordinal the
        // gate admits, its last row storing a cell.
        let layout = bfield(3, &container_of_test(&[(MAX_ORDINAL, TILE_ID)], ROWS_PER_TILE));
        let table = stream::Object {
            identifier: 900,
            type_number: 6001,
            version: Some(TABLE_VERSION.to_vec()),
            payload: [bfield(4, &layout), vfield(7, 3)].concat(),
        };
        let document = assemble(vec![tile_object(Some(TILE_VERSION), &[plain_row(ROWS_PER_TILE - 1)]), list_object(), table], true, &mut |_| Ok(()))
            .expect("the top-edge table reads");
        assert_eq!(document.tables[0].used_rows(), u64::from(u32::MAX) + 1);
        // And that last addressable row answers at its address.
        assert_eq!(document.tables[0].cell(u32::MAX, 0).unwrap().value, CellValue::Empty);
    }

    fn container_of_test(entries: &[(u64, u64)], rows_per_tile: u64) -> Vec<u8> {
        let mut c = Vec::new();
        for (ordinal, tile_id) in entries {
            c.extend(bfield(1, &[vfield(1, *ordinal), bfield(2, &vfield(1, *tile_id))].concat()));
        }
        c.extend(vfield(2, rows_per_tile));
        c
    }

    #[test]
    fn a_slot_unit_candidate_is_rejected_when_a_record_span_cannot_hold_a_record() {
        // The reviewer's buffer: 28 bytes, a text record at byte 0 whose
        // header byte 4 is `05`, and the empty record at byte 16. The word
        // reading frames both records; the direct reading puts the next
        // start 4 bytes after a record that cannot be shorter than 12, so
        // only the word candidate is structurally valid and it must win —
        // the span between EVERY pair of starts is checked, not only the
        // room after the last one. (The kind byte reads 03, text — the
        // record this test's comment has always described; the 02 it
        // carried was the number kind, whose 28-byte floor the round-2
        // finding exposes and would have refused BOTH readings of the
        // 16-byte span, for reasons this test never meant to probe.)
        let mut buffer = vec![0u8; 28];
        buffer[0] = 0x05;
        buffer[1] = crate::value::KIND_TEXT;
        buffer[4] = 0x05;
        buffer[16] = 0x05;
        let unit = choose_unit(&[0u16, 4], &buffer).expect("the word reading is the only structurally valid candidate");
        assert_eq!(unit, vec![0u32, 16], "the word reading frames both records");
    }

    #[test]
    fn the_ambiguous_row_from_the_round_five_probe_still_refuses() {
        // The reviewer's round-five trigger 1, proven against the
        // working tree: slots [0, 12], a 60-byte buffer with `05 02`
        // at byte 0 and `05 00` at bytes 12 and 48. BOTH readings pass
        // the 12-byte span floor, so this row is a genuine tie — and a
        // kind byte sitting at a candidate start must never select a
        // floor that eliminates the other reading: that byte is
        // evidence only for the reading that calls it a record header,
        // and choosing on it can serve every cell at the wrong offset.
        // A substituted value is the failure this crate forbids above
        // all others, so the row refuses, named as the tie it is.
        let mut buffer = vec![0u8; 60];
        buffer[0] = 0x05;
        buffer[1] = 0x02;
        buffer[12] = 0x05;
        buffer[48] = 0x05;
        let err = choose_unit(&[0u16, 12], &buffer).err();
        let detail = err.map(|why| why.to_string()).unwrap_or_default();
        assert!(
            detail.contains("both slot readings fit") && detail.contains("refusing rather than choosing"),
            "the tie must still refuse, got: {detail}"
        );
    }

    #[test]
    fn per_cell_refusals_survive_the_row_and_open_the_document() {
        // The reviewer's round-five trigger 2, proven against the
        // working tree: a kind-2 record holding the euro footprint
        // (byte 4 non-zero) and a computed record (byte 9 carrying the
        // computed bit) are PER-CELL refusals — CurrencyCell and
        // FormulaCell — on a document that opens. The row step must
        // not kill them: the document opens, the refused cell refuses
        // alone, and its empty neighbour still reads.
        let mut euro = vec![0u8; 16];
        euro[0] = 0x05;
        euro[1] = crate::value::KIND_NUMBER;
        euro[4] = 0x02; // the euro footprint byte
        let mut computed = vec![0u8; 12];
        computed[0] = 0x05;
        computed[1] = crate::value::KIND_NUMBER;
        computed[9] = 0x02; // the computed bit
        let mut empty = vec![0u8; 12];
        empty[0] = 0x05;
        let buffer = [euro.as_slice(), computed.as_slice(), empty.as_slice()].concat();
        let mut slots = vec![0xffu8; 510];
        slots[0] = 0;
        slots[1] = 0;
        slots[2] = 16;
        slots[3] = 0;
        slots[4] = 28;
        slots[5] = 0;
        let row = [vfield(1, 0), vfield(2, 3), vfield(5, 5), bfield(6, &buffer), bfield(7, &slots)].concat();
        let document =
            assemble(vec![tile_object(Some(TILE_VERSION), &[row]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))], true, &mut |_| {
                Ok(())
            })
            .expect("the document opens: these refusals are per cell, not per document");
        let cell = document.tables[0].cell(0, 0).err();
        assert!(matches!(cell, Some(Error::Refusal(Refusal::CurrencyCell { .. }))), "the euro footprint refuses as CurrencyCell, got {cell:?}");
        let cell = document.tables[0].cell(0, 1).err();
        assert!(matches!(cell, Some(Error::Refusal(Refusal::FormulaCell { .. }))), "the computed record refuses as FormulaCell, got {cell:?}");
        assert_eq!(document.tables[0].cell(0, 2).unwrap().value, CellValue::Empty, "the empty neighbour reads");
    }

    #[test]
    fn an_oversized_slot_array_refuses_on_its_count_before_its_values_decode() {
        // A 1 MiB field 7 is 524,288 slots: the count gate refuses on the
        // array's length, so the bytes are never decoded into slot values.
        let mut huge_slots = vec![0u8; 1 << 20];
        huge_slots[0] = 0;
        huge_slots[1] = 0;
        let row = [vfield(1, 0), vfield(2, 1), vfield(5, 5), bfield(6, &empty_cell()), bfield(7, &huge_slots)].concat();
        let err =
            assemble(vec![tile_object(Some(TILE_VERSION), &[row]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))], true, &mut |_| {
                Ok(())
            })
            .err();
        assert!(matches!(err, Some(Error::Guard(Guard::SlotCountsDiffer { expected: 255, found: 524_288, .. }))), "{err:?}");
    }

    #[test]
    fn the_row_charge_is_reached_and_can_refuse_on_its_own() {
        // The budget test must reach the row charge in `Tile::parse`, not
        // stop at an earlier charge elsewhere: call `Tile::parse` directly,
        // where the row is the only charge, and refuse it by size.
        let payload = bfield(5, &plain_row(0));
        let mut calls: Vec<usize> = Vec::new();
        let err = Tile::parse(TILE_ID, &payload, 255, 900, &mut |used| {
            calls.push(used);
            if used > 512 {
                return Err(Error::from(Guard::BudgetExceeded { limit: 512 }));
            }
            Ok(())
        })
        .err();
        assert!(matches!(err, Some(Error::Guard(Guard::BudgetExceeded { limit: 512 }))), "{err:?}");
        assert!(calls.iter().any(|&used| used > 512), "the refusal came from the row charge, whose size is {calls:?}");
        // Control: the same tile reads when the row fits the budget.
        Tile::parse(TILE_ID, &payload, 255, 900, &mut |_| Ok(())).expect("the tile reads when the row fits");
    }

    #[test]
    fn a_stored_empty_record_reports_its_tail_slots() {
        // The `Cell` contract: stored tail slots are reported as stored —
        // never silently dropped. A kind-0 record with one u32 after the
        // 12-byte header must surface that tail like every other kind
        // does. Measured over the 49 files in the sweep and the 12,521 records
        // they decode, exactly one kind-0 record appears — in `G1.numbers`, an
        // application-written document — and it is not the bare header: it
        // spans 20 bytes, two slots past the 12-byte header, which is what the
        // record-layer test in `value.rs` decodes. This row is built rather
        // than lifted from that file, because the corpus holds one such cell
        // and this test is about the row walk carrying a tail at all.
        let mut record = empty_cell();
        record.extend(7u32.to_le_bytes());
        let row = [vfield(1, 0), vfield(2, 1), vfield(5, 5), bfield(6, &record), bfield(7, &slots_one_filled())].concat();
        let payload = bfield(5, &row);
        let tile = Tile::parse(TILE_ID, &payload, 255, 900, &mut |_| Ok(())).expect("the tile reads");
        let stored = tile.rows.get(&0).expect("row 0 is stored");
        let start = usize::try_from(stored.offsets[0]).expect("the filled slot names a start");
        let cell = decode_record(&stored.buffer[start..], 0, None).expect("the record decodes");
        assert_eq!(cell.value, CellValue::Empty, "kind 0 stays an empty cell");
        assert_eq!(&*cell.tail_u32s, &[7u32], "the stored tail is reported as stored, not discarded");
    }

    #[test]
    fn the_row_charge_covers_each_records_tail_once() {
        // The round-seven placement: the tail pays at the row, where the
        // buffer charge already lives — once, when the row is parsed and
        // its cell buffer is kept. Relative form (no magic numbers): a
        // row whose single record carries one tail slot pays exactly
        // four bytes plus the one-allocation charge more than a row of
        // the measured empty 12-byte record; and adding a second empty
        // record grows the charge by the twelve bytes of buffer alone,
        // because an empty tail allocates nothing.
        let charges = |row: &Vec<u8>| {
            let payload = bfield(5, row);
            let mut calls: Vec<usize> = Vec::new();
            Tile::parse(TILE_ID, &payload, 255, 900, &mut |used| {
                calls.push(used);
                Ok(())
            })
            .expect("the tile reads");
            calls
        };
        let empty = charges(&plain_row(0));
        assert_eq!(empty.len(), 1, "one row, one charge");
        let mut one_tail = empty_cell();
        one_tail.extend(7u32.to_le_bytes());
        let tail_row = [vfield(1, 0), vfield(2, 1), vfield(5, 5), bfield(6, &one_tail), bfield(7, &slots_one_filled())].concat();
        let tail = charges(&tail_row);
        assert_eq!(tail.len(), 1, "one row, one charge");
        // The row's buffer grows by the four bytes of the one slot (4) and
        // the tail pays its slot again as RETENTION plus the allocation.
        assert_eq!(
            tail[0] - empty[0],
            4 + 4 + CELL_TAIL_RETENTION_OVERHEAD,
            "the one-slot tail charged its buffer byte, its retained slot and its allocation, once"
        );
        let mut two_empty = empty_cell();
        two_empty.extend(empty_cell());
        let mut slots = vec![0xffu8; 510];
        slots[0] = 0;
        slots[1] = 0;
        slots[2] = 12;
        slots[3] = 0;
        let double = charges(&[vfield(1, 0), vfield(2, 2), vfield(5, 5), bfield(6, &two_empty), bfield(7, &slots)].concat());
        assert_eq!(double[0] - empty[0], 12, "a second EMPTY record adds its buffer bytes and no tail charge");
    }

    #[test]
    fn a_word_unit_row_pays_the_same_charge_as_the_same_bytes_read_as_byte_offsets() {
        // The round-eight blocker: the tail charge read the UNSCALED slot
        // values, so a word-unit row under-charged its retained tails —
        // interior word pairs with a span of 15 or less charged nothing
        // at all. The charge must not depend on the unit the row's slots
        // are written in: the same records, the same retained bytes, the
        // same charge. Both readings hold 60-byte records at byte 0 and
        // byte 60 of a 120-byte buffer.
        let mut buffer = vec![0u8; 120];
        buffer[0] = 0x05;
        buffer[60] = 0x05;
        let slots = |values: [u16; 2]| {
            let mut s = vec![0xffu8; 510];
            for (i, v) in values.iter().enumerate() {
                s[i * 2] = u8::try_from(v & 0xff).expect("u16 low");
                s[i * 2 + 1] = u8::try_from(v >> 8).expect("u16 high");
            }
            s
        };
        let row_charge = |values: [u16; 2]| {
            let row = [vfield(1, 0), vfield(2, 2), vfield(5, 5), bfield(6, &buffer), bfield(7, &slots(values))].concat();
            let payload = bfield(5, &row);
            let mut calls: Vec<usize> = Vec::new();
            Tile::parse(TILE_ID, &payload, 255, 900, &mut |used| {
                calls.push(used);
                Ok(())
            })
            .expect("the row reads");
            assert_eq!(calls.len(), 1, "one row, one charge");
            calls[0]
        };
        // Words: 0 and 15 scaled by four land on bytes 0 and 60. The byte
        // reading dies on buffer[15] not starting a record, so the word
        // reading is the only one this row can mean.
        let word = row_charge([0, 15]);
        // Bytes: 0 and 60 start records; the word reading dies on 60*4
        // past the buffer. Same row, same retention, other unit.
        let byte = row_charge([0, 60]);
        assert_eq!(word, byte, "the same retained bytes charge the same whatever unit the slots are written in");
    }

    #[test]
    fn a_row_whose_tail_charge_the_budget_cannot_pay_refuses_at_parse() {
        // The budget test, at the new placement: a row holding one kind-0
        // record with a 64 KiB tail refuses at the row's own charge, one
        // byte below the total the row needs, and fits at exactly that
        // total. The refusal arrives before the row's buffer is kept.
        let mut record = empty_cell();
        record.resize(record.len() + 64 * 1024, 0);
        let row = [vfield(1, 0), vfield(2, 1), vfield(5, 5), bfield(6, &record), bfield(7, &slots_one_filled())].concat();
        let payload = bfield(5, &row);
        let mut needed = 0usize;
        Tile::parse(TILE_ID, &payload, 255, 900, &mut |used| {
            needed += used;
            Ok(())
        })
        .expect("the tile reads when the row is paid for");
        assert!(needed >= 64 * 1024, "the row's charge covers the tail bytes");
        let err = Tile::parse(TILE_ID, &payload, 255, 900, &mut |used| {
            if used > needed - 1 {
                return Err(Error::from(Guard::BudgetExceeded { limit: needed as u64 - 1 }));
            }
            Ok(())
        })
        .err();
        assert!(matches!(err, Some(Error::Guard(Guard::BudgetExceeded { limit })) if limit == needed as u64 - 1), "{err:?}");
        Tile::parse(TILE_ID, &payload, 255, 900, &mut |used| {
            if used > needed {
                return Err(Error::from(Guard::BudgetExceeded { limit: needed as u64 - 1 }));
            }
            Ok(())
        })
        .expect("the needed total fits");
    }

    #[test]
    fn a_cell_lookup_charges_nothing_a_second_time() {
        // The reviewer's double sweep: the tail charged on EVERY lookup
        // and the budget never refunds, so the second sweep of the same
        // document refused with `BudgetExceeded` while nothing new was
        // retained. Now the row pays its tails once at the parse, and a
        // lookup on an opened document charges nothing at all: neither
        // sweep adds a charge call, and both sweeps read every cell.
        let mut record = empty_cell();
        record.resize(record.len() + 4096, 0);
        let row = [vfield(1, 0), vfield(2, 1), vfield(5, 5), bfield(6, &record), bfield(7, &slots_one_filled())].concat();
        let mut calls: Vec<usize> = Vec::new();
        let document =
            assemble(vec![tile_object(Some(TILE_VERSION), &[row]), list_object(), table_object(900, 0, 3, Some(TABLE_VERSION))], true, &mut |used| {
                calls.push(used);
                Ok(())
            })
            .expect("the open pays for the rows, tails included");
        let charges_after_open = calls.len();
        assert!(charges_after_open > 0, "the open charged the rows");
        for sweep in 0..2 {
            for (_row, _column, outcome) in document.tables[0].cells() {
                outcome.expect("both sweeps read every cell: the tail was paid at the row, once");
            }
            assert_eq!(calls.len(), charges_after_open, "sweep {sweep} charged nothing new");
        }
    }

    #[test]
    fn a_budget_that_will_not_fit_refuses_a_tile_before_its_rows_are_kept() {
        // assemble pays for every retained row through the same closure;
        // a budget that fits no rows must refuse with BudgetExceeded, not
        // read the tile and report the overrun afterwards.
        let layout = bfield(3, &container_of_test(&[(0, TILE_ID)], 256));
        let table = stream::Object {
            identifier: 900,
            type_number: 6001,
            version: Some(TABLE_VERSION.to_vec()),
            payload: [bfield(4, &layout), vfield(7, 3)].concat(),
        };
        let err = assemble(vec![tile_object(Some(TILE_VERSION), &[plain_row(0)]), list_object(), table], true, &mut |_| {
            Err(Error::from(Guard::BudgetExceeded { limit: 0 }))
        })
        .err();
        assert!(matches!(err, Some(Error::Guard(Guard::BudgetExceeded { limit: 0 }))), "{err:?}");
    }
}
