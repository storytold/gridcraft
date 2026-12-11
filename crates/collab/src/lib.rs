//! Co-editing (plugin protocol 2): the workbook as a shared Yjs document.
//!
//! GridCraft schema 1 (normative in `docs/collab.md`) maps a workbook onto Yjs shared types:
//! root `meta` `{app, schema, title}`, root `sheets` (an array of sheet ids), a root map
//! `sheet:<id>` per sheet (name, row and column id arrays, cells keyed `<rowId>:<colId>`,
//! row and column properties, merges and the other sheet features), `book` (workbook-level
//! settings) and `styles` (cell styles by content hash).
//!
//! A [`Replica`] keeps one such document in step with the engine's workbook: [`Replica::seed`]
//! shares a workbook, [`Replica::commit`] turns each committed command into one transaction,
//! [`Replica::apply_update`] and [`Replica::refresh`] bring remote changes back into the model, and
//! [`Replica::undo`] is the per-user undo. Values travel, never results: every peer recalculates.
//!
//! [`crypto`] (the end-to-end encryption of section 4 of the protocol) and [`awareness`] (the
//! y-protocols awareness encoding: who's there and their selections) are `craft-collab`'s, shared
//! with the other Craft apps. Nothing here knows about plugins, processes or the UI.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod input;
mod replica;

// The part every Craft app shares: limits and payload encoding, the end-to-end encryption and the
// awareness encoding. What this crate adds is GridCraft's document: the workbook as Yjs types.
pub use craft_collab::{CollabError, FORMAT, MAX_AWARENESS, MAX_UPDATE, awareness, b64_decode, b64_encode, crypto, new_client_id, random_bytes};
pub use replica::{Axis, Refreshed, Replica, StructOp, fingerprint};

/// This app in the shared document's `meta.app`.
pub const APP: &str = "gridcraft";
/// The document schema this build reads and writes (`meta.schema`).
pub const SCHEMA: u32 = 1;

/// A small deterministic generator (SplitMix64) for row, column and sheet ids, seeded randomly.
#[derive(Clone, Debug)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Rng {
        let mut b = [0u8; 8];
        let extra = if random_bytes(&mut b).is_ok() { u64::from_le_bytes(b) } else { 0 };
        Rng(seed ^ extra ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// An 8-character base36 id (`[0-9a-z]{8}`).
    pub(crate) fn id(&mut self) -> String {
        const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
        let mut v = self.next();
        let mut s = String::with_capacity(8);
        for _ in 0..8 {
            s.push(DIGITS.get((v % 36) as usize).copied().unwrap_or(b'0') as char);
            v /= 36;
        }
        s
    }
}

#[cfg(test)]
mod tests;
