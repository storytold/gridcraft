//! GridCraft file formats: a reader for the `.numbers` package used by Apple's
//! spreadsheet application (read-only).
//!
//! Clean-room work under AGENTS.md rule 23: the single source of format
//! knowledge is the behaviour specification measured from documents authored
//! for the GridCraft project; no third-party implementation, schema dump or
//! application install was read. Where the specification proves a byte
//! grammar, this crate implements it; where it is silent, this crate refuses
//! with a typed [`Refusal`] or [`Guard`] instead of guessing — every unproven
//! feature names itself in the refusal.
//!
//! The proven reading path, end to end: the zip container (every entry
//! STORED, no data descriptors) → IWA chunks (`00`, 24-bit little-endian
//! length, raw Snappy block, at most 65,536 decompressed bytes) → object
//! streams (`ArchiveInfo{identifier, MessageInfo{type, version, length}}`
//! then raw payloads) → table objects (type 6001) owning tiles (type 6002) →
//! row records (tile field 5; storage version 5; cell buffer in field 6
//! walked by the field-7 column index array of 16-bit slots — `max(255,
//! the table's declared columns)` of them, `0xFFFF` for "no cell here" —
//! whose unit, direct byte offsets or four-byte word indexes, is settled
//! per row by test, never by co-occurring features) → cell records
//! (`05 <kind>`; number =
//! IEEE-754-2008 decimal128 in Binary Integer Decimal, little endian; text =
//! a shared-string index; date = float64 seconds since 2001-01-01).
//!
//! Everything that could be a silent wrong answer refuses instead: formula
//! cells (including the kind-0 record that stores no value), measured
//! currency footprints, kind-2 cells carrying the byte the measurement ties
//! to nothing, duration cells, error cells, the decimal128 continuation
//! form, kinds outside the proven list, and whole-document facts — rows of
//! an unproven storage version, slot arrays that disagree with the table's
//! sizing rule or fit neither slot reading, walked objects without a version
//! entry or with one no measured document carries, tiles and string lists
//! the package does not hold, container features like compression and
//! encryption, and an archive whose parts do not sit under `Index/` with
//! the `.iwa` suffix. A tile or string list shared by several tables is
//! parsed once and shared as one allocation. A refusal never comes with a substituted
//! value; it reports what it found, and guards name their location — the
//! address and enumeration guards refuse one lookup on a document that
//! opened, while the rest of that document stays readable.
//!
//! All entry points work on byte slices, so the crate builds for WebAssembly.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod container;
mod error;
mod read;
mod snappy;
mod stream;
mod value;

pub use error::{Error, FormatError, Guard, Location, Refusal};
pub use read::{Document, Sheet, Table, read_numbers};
pub use value::{Cell, CellValue, Date, Number};
