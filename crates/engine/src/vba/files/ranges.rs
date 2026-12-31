//! Exact cooperative byte-range leases, shared by every native GridCraft process.
//! A bounded slot registry is serialized with an OS-locked gate. Slot OS locks,
//! rather than persisted PIDs, determine liveness after normal close or process death.
//! Keep Access alive across actual I/O so another process cannot acquire a conflicting
//! range between inspection and access. Ordinary foreign applications do not consult it.
use super::{Channel, LIMIT, R, err, sharing};
use std::{
    fs::{File, TryLockError},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::Arc,
};
const SLOTS: u16 = 128;
type LiveRanges = (Vec<(u64, u64)>, Option<u16>);
#[derive(Clone)]
pub(super) struct Lease {
    slot: u16,
    pub start: u64,
    pub end: u64,
    pub whole: bool,
    #[cfg(windows)]
    pub native: bool,
    _file: Arc<sharing::LeaseFile>,
}
pub(super) struct Access {
    _gate: File,
    pub available: u64,
    pub blocked: bool,
}
fn gate(path: &Path) -> R<(std::path::PathBuf, File)> {
    let directory = sharing::directory(path)?;
    let file = sharing::sidecar(&directory.join("gate"), true)?.ok_or_else(|| err(70, "Cannot open range gate"))?;
    for _ in 0..64 {
        match file.try_lock() {
            Ok(()) => return Ok((directory, file)),
            Err(TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(1)),
            Err(_) => return Err(err(70, "Cannot lock range gate")),
        }
    }
    Err(err(70, "File range gate is busy"))
}
/// Return active slot ranges and the first available slot. The gate must be held.
fn scan(directory: &Path, owned: &[Lease]) -> R<LiveRanges> {
    let mut ranges = Vec::new();
    let mut free = None;
    for slot in 0..SLOTS {
        if owned.iter().any(|lease| lease.slot == slot) {
            continue;
        }
        let Some(mut probe) = sharing::sidecar(&directory.join(format!("range-{slot:03}")), false)? else {
            free.get_or_insert(slot);
            continue;
        };
        match probe.try_lock() {
            Ok(()) => {
                free.get_or_insert(slot);
            }
            Err(TryLockError::WouldBlock) => {
                let mut data = [0u8; 16];
                probe.read_exact(&mut data).map_err(|_| err(70, "Cannot inspect active byte range"))?;
                let mut lo = [0; 8];
                let mut hi = [0; 8];
                lo.copy_from_slice(&data[..8]);
                hi.copy_from_slice(&data[8..]);
                let (start, end) = (u64::from_le_bytes(lo), u64::from_le_bytes(hi));
                if start >= end || end > LIMIT {
                    return Err(err(70, "Invalid active byte range"));
                }
                ranges.push((start, end));
            }
            Err(_) => return Err(err(70, "Cannot inspect range lease")),
        }
    }
    Ok((ranges, free))
}
/// Normalize the VBA inclusive range to a half-open byte range, without moving the cursor.
pub(super) fn bounds(ch: &Channel, p: &serde_json::Value) -> R<(u64, u64, bool)> {
    if matches!(ch.mode.as_str(), "input" | "output" | "append") || p.get("start").is_none_or(serde_json::Value::is_null) {
        return Ok((0, LIMIT, true));
    }
    let first =
        p.get("start").and_then(serde_json::Value::as_u64).filter(|n| *n > 0 && *n <= i32::MAX as u64).ok_or_else(|| err(63, "Bad record number"))?;
    let last = p
        .get("end")
        .and_then(serde_json::Value::as_u64)
        .filter(|n| *n >= first && *n <= i32::MAX as u64)
        .ok_or_else(|| err(63, "Bad record range"))?;
    let size = if ch.random { ch.len } else { 1 };
    let start = (first - 1).checked_mul(size).ok_or_else(|| err(63, "Bad record range"))?;
    let end = last.checked_mul(size).filter(|n| *n <= LIMIT).ok_or_else(|| err(63, "Range exceeds the 8 MiB file grant"))?;
    Ok((start, end, false))
}
impl Lease {
    pub fn acquire(path: &Path, start: u64, end: u64, whole: bool) -> R<Self> {
        let (directory, _gate) = gate(path)?;
        let (ranges, free) = scan(&directory, &[])?;
        if ranges.iter().any(|(lo, hi)| start < *hi && *lo < end) {
            return Err(err(70, "File range is already locked"));
        }
        let slot = free.ok_or_else(|| err(67, "At most 128 active byte ranges per file"))?;
        let mut file = sharing::sidecar(&directory.join(format!("range-{slot:03}")), true)?.ok_or_else(|| err(70, "Cannot create range lease"))?;
        file.seek(SeekFrom::Start(0))
            .and_then(|_| file.write_all(&start.to_le_bytes()))
            .and_then(|_| file.write_all(&end.to_le_bytes()))
            .and_then(|_| file.set_len(16))
            .map_err(|_| err(70, "Cannot publish range lease"))?;
        file.try_lock_shared().map_err(|_| err(70, "Cannot acquire range lease"))?;
        Ok(Self {
            slot,
            start,
            end,
            whole,
            _file: Arc::new(sharing::LeaseFile(file)),
            #[cfg(windows)]
            native: false,
        })
    }
}
/// Reads receive only the accessible prefix; writes must fit it completely.
pub(super) fn access(path: &Path, owned: &[Lease], offset: u64, count: u64) -> R<Access> {
    let (directory, gate) = gate(path)?;
    let (ranges, _) = scan(&directory, owned)?;
    let end = offset.checked_add(count).filter(|n| *n <= LIMIT).ok_or_else(|| err(63, "Bad access range"))?;
    let mut available = count;
    for (lo, hi) in ranges {
        if offset < hi && lo < end {
            available = available.min(lo.saturating_sub(offset));
        }
    }
    if available == 0 && count != 0 {
        return Err(err(70, "File bytes are locked by another channel"));
    }
    Ok(Access { _gate: gate, available, blocked: available < count })
}

#[cfg(all(test, unix))]
mod tests {
    use super::{Lease, access};

    #[test]
    fn last_owner_releases_range_even_when_a_spawn_retains_the_descriptor() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("original-synthetic-lock.bin");
        std::fs::write(&path, b"01234567").unwrap();
        let lease = Lease::acquire(&path, 0, 4, false).unwrap();
        let request = lease.clone();
        // dup and fork retain the same Unix open-file description. Keep that
        // descriptor open while checking the actual registry access policy.
        let inherited = lease._file.try_clone().unwrap();
        drop(lease);
        assert!(access(&path, &[], 0, 1).is_err(), "an active request must still own its range");
        drop(request);
        assert!(access(&path, &[], 0, 1).is_ok(), "an unrelated spawn must not retain a closed channel's range");
        drop(inherited);
    }
}
