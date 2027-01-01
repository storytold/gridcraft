//! Awareness (y-protocols encoding): who's in the room, and where their cursors are.
//!
//! An update is `varuint(count)` then, per client, `varuint(clientId) varuint(clock)
//! varstring(state JSON)`; the state `null` means the client left. GridCraft's state is
//! `{user: {id, name, color}, cursor: {sheet, row, col}, selection: {sheet, ranges: [[rowId,
//! colId, rowId, colId]]}}` with schema-1 ids. A client that hasn't renewed its state for 30 s
//! is gone (peers renew every 15 s).

use std::collections::{BTreeMap, VecDeque};

use serde_json::Value as Json;

use crate::CollabError;

/// A peer is forgotten after this long without an update (milliseconds).
pub const TIMEOUT_MS: u64 = 30_000;
/// The local state is sent again after this long, so others don't forget us.
pub const RENEW_MS: u64 = 15_000;
/// The most departure records kept. A room member can send an update for any client id, so
/// the map cannot grow for the life of the room: past this many, the oldest departures are
/// dropped. Dropping one loses its protection against a late update, so the cap is far above
/// the number of peers a room holds.
pub const MAX_DEPARTURES: usize = 1024;

/// One client's entry.
#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    pub clock: u64,
    /// `None`: the client left.
    pub state: Option<Json>,
    /// When it last changed (the caller's clock, milliseconds).
    pub seen: u64,
}

/// The awareness states of a room, ours included.
#[derive(Clone, Debug, Default)]
pub struct Awareness {
    pub client_id: u64,
    pub clock: u64,
    pub local: Option<Json>,
    pub peers: BTreeMap<u64, Peer>,
    /// (clock, when seen) of peers that left: retained after they disappear from `peers` so a
    /// delayed older presence update cannot bring them back.
    pub departures: BTreeMap<u64, (u64, u64)>,
    /// The departures in the order they were recorded, so the oldest can be dropped when the
    /// map is full.
    departure_order: VecDeque<(u64, u64)>,
}

fn write_varuint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn read_varuint(data: &[u8], pos: &mut usize) -> Result<u64, CollabError> {
    let mut v: u64 = 0;
    let mut shift = 0u32;
    loop {
        let b = *data.get(*pos).ok_or_else(|| CollabError::Corrupt("awareness: truncated".into()))?;
        *pos += 1;
        if shift >= 64 {
            return Err(CollabError::Corrupt("awareness: number too long".into()));
        }
        let payload = u64::from(b & 0x7f);
        if payload > (u64::MAX >> shift) {
            return Err(CollabError::Corrupt("awareness: number too large".into()));
        }
        v |= payload << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
        shift += 7;
    }
}

fn read_string(data: &[u8], pos: &mut usize) -> Result<String, CollabError> {
    let len = usize::try_from(read_varuint(data, pos)?).map_err(|_| CollabError::Corrupt("awareness: length".into()))?;
    let end = pos.checked_add(len).filter(|e| *e <= data.len()).ok_or_else(|| CollabError::Corrupt("awareness: truncated".into()))?;
    let s = std::str::from_utf8(data.get(*pos..end).unwrap_or_default()).map_err(|_| CollabError::Corrupt("awareness: not UTF-8".into()))?;
    *pos = end;
    Ok(s.to_string())
}

/// Encodes entries `(clientId, clock, state)`.
pub fn encode(entries: &[(u64, u64, Option<&Json>)]) -> Vec<u8> {
    let mut out = Vec::new();
    write_varuint(&mut out, entries.len() as u64);
    for (id, clock, state) in entries {
        write_varuint(&mut out, *id);
        write_varuint(&mut out, *clock);
        let text = state.map(|s| s.to_string()).unwrap_or_else(|| "null".into());
        write_varuint(&mut out, text.len() as u64);
        out.extend_from_slice(text.as_bytes());
    }
    out
}

/// Decodes an update into `(clientId, clock, state)` entries.
pub fn decode(data: &[u8]) -> Result<Vec<(u64, u64, Option<Json>)>, CollabError> {
    if data.len() > crate::MAX_AWARENESS {
        return Err(CollabError::TooLarge { size: data.len(), limit: crate::MAX_AWARENESS });
    }
    let mut pos = 0;
    let n = read_varuint(data, &mut pos)?;
    if n > 10_000 {
        return Err(CollabError::Corrupt("awareness: too many clients".into()));
    }
    let mut out = Vec::new();
    for _ in 0..n {
        let id = read_varuint(data, &mut pos)?;
        let clock = read_varuint(data, &mut pos)?;
        let text = read_string(data, &mut pos)?;
        let state: Json = serde_json::from_str(&text).map_err(|e| CollabError::Corrupt(format!("awareness: {e}")))?;
        out.push((id, clock, (!state.is_null()).then_some(state)));
    }
    Ok(out)
}

impl Awareness {
    pub fn new(client_id: u64) -> Awareness {
        Awareness { client_id, ..Default::default() }
    }

    /// Sets our state; returns the update to send.
    pub fn set_local(&mut self, state: Option<Json>) -> Vec<u8> {
        self.clock += 1;
        self.local = state;
        self.local_update()
    }

    /// Our current state as an update (to renew it, or for a newcomer).
    pub fn local_update(&self) -> Vec<u8> {
        encode(&[(self.client_id, self.clock, self.local.as_ref())])
    }

    /// Applies a peer's update. Returns whether anything visible changed.
    pub fn apply(&mut self, data: &[u8], now: u64) -> Result<bool, CollabError> {
        let mut changed = false;
        for (id, clock, state) in decode(data)? {
            if id == self.client_id {
                continue;
            }
            if let Some((left_at, _)) = self.departures.get(&id)
                && clock <= *left_at
            {
                // A presence update from before the departure arrived late: ignore it.
                continue;
            }
            if state.is_none() {
                self.record_departure(id, clock, now);
            }
            let newer = match self.peers.get(&id) {
                Some(p) => clock > p.clock || (clock == p.clock && state.is_none() && p.state.is_some()),
                None => true,
            };
            if newer {
                let same = self.peers.get(&id).is_some_and(|p| p.state == state);
                self.peers.insert(id, Peer { clock, state, seen: now });
                changed |= !same;
            } else if let Some(p) = self.peers.get_mut(&id)
                && clock == p.clock
            {
                p.seen = now;
            }
        }
        Ok(changed)
    }

    /// Forgets peers not heard of for [`TIMEOUT_MS`] and those that left. Returns whether any went.
    pub fn prune(&mut self, now: u64) -> bool {
        let before = self.peers.len();
        let timed_out: Vec<(u64, u64)> =
            self.peers.iter().filter(|(_, p)| p.state.is_some() && now.saturating_sub(p.seen) >= TIMEOUT_MS).map(|(id, p)| (*id, p.clock)).collect();
        for (id, clock) in timed_out {
            self.record_departure(id, clock, now);
        }
        self.peers.retain(|_, p| p.state.is_some() && now.saturating_sub(p.seen) < TIMEOUT_MS);
        // A departure's clock is kept as long as the map holds it: a delayed older presence
        // must never resurrect the peer. The map is bounded, so the oldest departures are
        // dropped once there are more than `MAX_DEPARTURES` of them.
        before != self.peers.len()
    }

    /// Records that the peer `id` left at `clock`, keeping the departure map bounded.
    fn record_departure(&mut self, id: u64, clock: u64, now: u64) {
        self.departures.insert(id, (clock, now));
        self.departure_order.push_back((id, clock));
        while self.departures.len() > MAX_DEPARTURES {
            let Some((old_id, old_clock)) = self.departure_order.pop_front() else { break };
            // A peer that left again has a newer record; that one is dropped last.
            if self.departures.get(&old_id).is_some_and(|&(c, _)| c == old_clock) {
                self.departures.remove(&old_id);
            }
        }
    }

    /// The peers present now, with their state.
    pub fn present(&self) -> impl Iterator<Item = (u64, &Json)> {
        self.peers.iter().filter_map(|(id, p)| p.state.as_ref().map(|s| (*id, s)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encode_decode_and_apply() {
        let mut a = Awareness::new(1);
        let mut b = Awareness::new(2);
        let up = a.set_local(Some(json!({"user": {"id": "u1", "name": "Ann", "color": "#3B7DD8"}})));
        assert!(b.apply(&up, 0).expect("apply"));
        assert_eq!(b.present().count(), 1);
        // A replay of the same clock changes nothing; an older one is ignored.
        assert!(!b.apply(&up, 10).expect("apply"));
        let up2 = a.set_local(Some(json!({"user": {"name": "Ann B"}})));
        assert!(b.apply(&up2, 20).expect("apply"));
        assert!(!b.apply(&up, 30).expect("apply"));
        assert_eq!(b.peers[&1].state.as_ref().map(|s| s["user"]["name"].clone()), Some(json!("Ann B")));
        // Leaving.
        let bye = a.set_local(None);
        assert!(b.apply(&bye, 40).expect("apply"));
        b.prune(40);
        assert_eq!(b.present().count(), 0);
        // Our own entry is never a peer.
        assert!(!a.apply(&up2, 0).expect("apply"));
    }

    #[test]
    fn timeouts_and_garbage() {
        let mut a = Awareness::new(1);
        let mut b = Awareness::new(2);
        b.apply(&a.set_local(Some(json!({"x": 1}))), 0).expect("apply");
        assert!(!b.prune(TIMEOUT_MS - 1));
        assert!(b.prune(TIMEOUT_MS));
        assert!(decode(&[5]).is_err());
        assert!(decode(&[1, 1, 1, 9, b'{']).is_err());
        assert!(decode(&[0xff; 20]).is_err());
        assert_eq!(decode(&encode(&[(300, 70000, None)])).expect("decode"), vec![(300, 70000, None)]);
    }

    #[test]
    fn the_departure_map_is_bounded() {
        let mut a = Awareness::new(1);
        // A room member can send an update for any client id, so the departure map cannot
        // grow for the life of the room.
        let last = MAX_DEPARTURES as u64 + 51;
        for id in 2..=last {
            a.apply(&encode(&[(id, 1, None)]), 0).expect("apply");
        }
        assert_eq!(a.departures.len(), MAX_DEPARTURES);
        // The oldest departures are the ones dropped.
        assert!(!a.departures.contains_key(&2));
        // A departure still remembered keeps a late update from reviving the peer.
        assert!(a.departures.contains_key(&last));
        assert!(!a.apply(&encode(&[(last, 1, Some(&json!({"x": 1})))]), 1).expect("apply"));
        assert!(!a.present().any(|(id, _)| id == last), "the departed peer stays gone");
    }

    #[test]
    fn a_ten_byte_varuint_must_fit_in_u64() {
        let mut valid = [0xffu8; 10];
        valid[9] = 0x01;
        let mut at = 0;
        assert_eq!(read_varuint(&valid, &mut at), Ok(u64::MAX));
        let mut too_wide = [0xffu8; 10];
        too_wide[9] = 0x7f;
        let mut at = 0;
        assert!(read_varuint(&too_wide, &mut at).is_err(), "the tenth byte has room for one payload bit");
    }

    #[test]
    fn a_departed_peer_cannot_come_back_with_an_old_presence() {
        let mut a = Awareness::new(1);
        let mut b = Awareness::new(2);
        a.apply(&b.set_local(Some(json!({"x": 1}))), 0).unwrap();
        let left = b.set_local(None);
        a.apply(&left, 1).unwrap();
        assert!(a.prune(1));
        a.apply(&encode(&[(2, 0, Some(&json!({"x": 1})))]), 2).unwrap();
        assert_eq!(a.present().count(), 0, "a delayed update from before the departure is stale");
        a.apply(&encode(&[(2, 3, Some(&json!({"x": 2})))]), 3).unwrap();
        assert_eq!(a.present().count(), 1, "a genuinely new presence is accepted");
    }
}
