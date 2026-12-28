//! One explicitly authorized OS file per workbook; VBA channels only hold bounded cursors.
#[path = "files/ranges.rs"]
mod ranges;
#[path = "files/sharing.rs"]
mod sharing;
use serde_json::{Value as Json, json};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
};
const LIMIT: u64 = 8 << 20;
const RECORD: u64 = 1 << 20;
type R<T> = std::result::Result<T, (i32, String)>;
fn err(n: i32, s: &str) -> (i32, String) {
    (n, s.into())
}
/// The `Open` statement's lock clause ([MS-VBAL] 5.4.5.1): which operations other agents are
/// denied while the channel is open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lock {
    Shared,
    Read,
    Write,
    ReadWrite,
}
impl Lock {
    fn parse(text: &str) -> Option<Lock> {
        Some(match text {
            "shared" => Lock::Shared,
            "lockread" => Lock::Read,
            "lockwrite" => Lock::Write,
            "lockreadwrite" => Lock::ReadWrite,
            _ => return None,
        })
    }
    /// Whether this lock denies another agent an open with this access.
    fn denies(self, read: bool, write: bool) -> bool {
        match self {
            Lock::Shared => false,
            Lock::Read => read,
            Lock::Write => write,
            Lock::ReadWrite => read || write,
        }
    }
}
#[derive(Clone)]
struct Channel {
    random: bool,
    mode: String,
    column: u64,
    read: bool,
    write: bool,
    lock: Lock,
    width: u16,
    len: u64,
    position: u64,
    _lease: sharing::Lease,
    ranges: Vec<ranges::Lease>,
}
struct Grant {
    parent: Option<cap_std::fs::Dir>,
    file: File,
    path: PathBuf,
    writable: bool,
    /// The data-file lock is independent of the exact sharing matrix in sidecar leases.
    os_locked: bool,
    channels: BTreeMap<u16, Channel>,
}
#[derive(Default)]
pub struct State {
    docs: BTreeMap<u64, Grant>,
}

fn read_text_line(g: &mut Grant, ch: &Channel, length: u64) -> R<Json> {
    if ch.mode != "input" || !ch.read {
        return Err(err(54, "Line Input requires Input mode"));
    }
    let offset = ch.position.saturating_sub(1);
    if offset >= length {
        return Err(err(62, "Input past end of file"));
    }
    let access = ranges::access(&g.path, &ch.ranges, offset, (length - offset).min(RECORD + 2))?;
    let available = access.available;
    let mut bytes = vec![0; available as usize];
    g.file.seek(SeekFrom::Start(offset)).and_then(|_| g.file.read_exact(&mut bytes)).map_err(|_| err(57, "File read failed"))?;
    let (end, count) = if let Some(end) = bytes.iter().position(|b| *b == b'\r') {
        (end, end + if bytes.get(end + 1) == Some(&b'\n') { 2 } else { 1 })
    } else {
        if access.blocked {
            return Err(err(70, "Line crosses a locked file range"));
        }
        if length - offset > RECORD {
            return Err(err(7, "Line exceeds 1 MiB"));
        }
        (bytes.len(), bytes.len())
    };
    if end as u64 > RECORD {
        return Err(err(7, "Line exceeds 1 MiB"));
    }
    Ok(json!({"data":crate::io::base64_encode(&bytes[..end]),"position":ch.position,"count":count}))
}
impl State {
    pub(crate) fn output_parent(&self, uid: u64, path: &std::path::Path) -> Option<&cap_std::fs::Dir> {
        self.docs.get(&uid).filter(|g| g.path == path && g.writable && g.channels.is_empty())?.parent.as_ref()
    }
    pub(crate) fn snapshot(&mut self, uid: u64, path: &std::path::Path) -> R<(Vec<u8>, bool)> {
        let grant =
            self.docs.get_mut(&uid).filter(|g| g.path == path).ok_or_else(|| err(70, "Open requires an explicitly authorized workbook file"))?;
        if !grant.channels.is_empty() {
            return Err(err(55, "Close raw file channels before opening a workbook"));
        }
        let size = grant.file.metadata().map_err(|_| err(57, "Cannot inspect workbook"))?.len();
        if size > LIMIT {
            return Err(err(7, "Workbook exceeds the 8 MiB file grant"));
        }
        let mut bytes = vec![0; size as usize];
        let access = ranges::access(&grant.path, &[], 0, size)?;
        if access.blocked {
            return Err(err(70, "Workbook contains locked file bytes"));
        }
        grant
            .file
            .seek(SeekFrom::Start(0))
            .and_then(|_| grant.file.read_exact(&mut bytes))
            .map_err(|_| err(57, "Cannot read authorized workbook"))?;
        Ok((bytes, grant.writable))
    }

    // The handle comes from the host's atomic save, never from a macro-supplied reopen.
    pub(crate) fn replace_written(&mut self, uid: u64, path: &std::path::Path, file: File) {
        if let Some(g) = self.docs.get_mut(&uid).filter(|g| g.path == path && g.writable && g.channels.is_empty()) {
            g.file = file;
        }
    }

    pub fn configure(&mut self, uid: u64, p: &Json) -> R<Json> {
        let path = p.get("path").ok_or_else(|| err(5, "path is required; null revokes"))?;
        if path.is_null() {
            self.docs.remove(&uid);
            return Ok(self.status(uid));
        }
        let text = path.as_str().filter(|s| !s.is_empty() && s.len() <= 4096 && !s.contains('\0')).ok_or_else(|| err(52, "Invalid file path"))?;
        let boolean = |key: &str| -> R<bool> {
            p.get(key).map(|v| v.as_bool().ok_or_else(|| err(5, "Expected a boolean permission"))).transpose().map(|v| v.unwrap_or(false))
        };
        let writable = boolean("writable")?;
        let create = boolean("create")?;
        if create && !writable {
            return Err(err(70, "Creation requires write authorization"));
        }
        crate::file_access::check_read(text).map_err(|_| err(70, "File is outside automation read authority"))?;
        if writable {
            crate::file_access::check_write(text).map_err(|_| err(70, "File is outside automation write authority"))?;
        }
        let path = PathBuf::from(text);
        let path = if path.exists() {
            path.canonicalize().map_err(|_| err(70, "Cannot resolve file"))?
        } else {
            if !create {
                return Err(err(53, "File does not exist"));
            }
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."))
                .canonicalize()
                .map_err(|_| err(76, "Directory does not exist"))?
                .join(path.file_name().ok_or_else(|| err(52, "Invalid filename"))?)
        };
        let text = path.to_str().ok_or_else(|| err(52, "Invalid file path"))?;
        let mut parent = None;
        let file = if writable {
            let roots = crate::file_access::current();
            let (directory, leaf) = crate::file_access::write_parent(text, roots.as_deref()).map_err(|_| err(70, "Cannot authorize file parent"))?;
            let mut options = cap_std::fs::OpenOptions::new();
            options.read(true).write(true).create_new(create && !path.exists());
            let file = directory.open_with(leaf, &options).map(cap_std::fs::File::into_std).map_err(|_| err(70, "Cannot authorize file"))?;
            parent = Some(directory);
            file
        } else {
            crate::file_access::open_read(text).map_err(|_| err(70, "Cannot authorize file"))?
        };
        let meta = file.metadata().map_err(|_| err(57, "Cannot inspect file"))?;
        if !meta.is_file() || meta.len() > LIMIT {
            return Err(err(70, "Only regular files up to 8 MiB are supported"));
        }
        self.docs.insert(uid, Grant { parent, file, path, writable, os_locked: false, channels: BTreeMap::new() });
        Ok(self.status(uid))
    }
    pub fn status(&self, uid: u64) -> Json {
        match self.docs.get(&uid) {
            None => json!({"configured":false}),
            Some(g) => json!({"configured":true,"path":g.path,"writable":g.writable,"openFiles":g.channels.len()}),
        }
    }
    pub fn close(&mut self, uid: u64) {
        self.docs.remove(&uid);
    }
    pub fn reset(&mut self, uid: u64) {
        if let Some(g) = self.docs.get_mut(&uid) {
            if g.release_ranges(None).is_err() {
                // Closing the capability also releases any native lock whose explicit
                // unlock failed. Do not keep authorization with an untracked OS lock.
                self.docs.remove(&uid);
                return;
            }
            g.channels.clear();
            g.unlock();
        }
    }
    pub fn call(&mut self, uid: u64, p: &Json) -> Json {
        match self.request(uid, p) {
            Ok(v) => v,
            Err((number, description)) => json!({"error":{"number":number,"description":description}}),
        }
    }
    fn request(&mut self, uid: u64, p: &Json) -> R<Json> {
        let op = p.get("op").and_then(Json::as_str).ok_or_else(|| err(5, "Missing operation"))?;
        if op == "freefile" && !self.docs.contains_key(&uid) {
            return Ok(json!(if p.get("high") == Some(&json!(true)) { 256 } else { 1 }));
        }
        if op == "open" {
            return self.open_channel(uid, p);
        }
        let g = self.docs.get_mut(&uid).ok_or_else(|| err(70, "No file is authorized for this workbook"))?;
        if op == "freefile" {
            let range = if p.get("high") == Some(&json!(true)) { 256..=511 } else { 1..=255 };
            return range.into_iter().find(|n| !g.channels.contains_key(n)).map(|n| json!(n)).ok_or_else(|| err(67, "Too many files"));
        }
        if op == "close" && p.get("all") == Some(&json!(true)) {
            g.release_ranges(None)?;
            g.channels.clear();
            g.unlock();
            return Ok(Json::Null);
        }
        let n = p.get("number").and_then(Json::as_u64).filter(|n| (1..=511).contains(n)).ok_or_else(|| err(52, "Bad file number"))? as u16;
        if op == "close" {
            g.release_ranges(Some(n))?;
            if g.channels.remove(&n).is_none() {
                return Err(err(52, "File is not open"));
            }
            if g.channels.is_empty() {
                g.unlock();
            }
            return Ok(Json::Null);
        }
        let ch = g.channels.get(&n).cloned().ok_or_else(|| err(52, "File is not open"))?;
        if matches!(op, "lock" | "unlock") {
            let (start, end, whole) = ranges::bounds(&ch, p)?;
            if op == "lock" {
                let mut lease = ranges::Lease::acquire(&g.path, start, end, whole)?;
                g.lock_range(&mut lease)?;
                if let Some(channel) = g.channels.get_mut(&n) {
                    channel.ranges.push(lease);
                }
            } else {
                if whole {
                    g.release_ranges(Some(n))?;
                    if let Some(channel) = g.channels.get_mut(&n) {
                        channel.ranges.clear();
                    }
                } else {
                    let index = ch
                        .ranges
                        .iter()
                        .position(|lease| !lease.whole && lease.start == start && lease.end == end)
                        .ok_or_else(|| err(70, "Unlock must match a range owned by this channel"))?;
                    if let Some(channel) = g.channels.get_mut(&n) {
                        if let Some(lease) = channel.ranges.get_mut(index) {
                            release_range(&g.file, lease)?;
                        }
                        channel.ranges.remove(index);
                    }
                }
            }
            return Ok(Json::Null);
        }
        let length = g.file.metadata().map_err(|_| err(57, "Cannot inspect file"))?.len();
        if length > LIMIT {
            return Err(err(7, "File exceeds 8 MiB"));
        }
        if op == "info" {
            return Ok(
                json!({"random":ch.random,"mode":ch.mode,"column":ch.column,"width":ch.width,"length":ch.len,"position":ch.position,"bytes":length}),
            );
        }
        if op == "line" {
            return read_text_line(g, &ch, length);
        }
        if op == "field" {
            if !matches!(ch.mode.as_str(), "input" | "binary") || !ch.read {
                return Err(err(54, "Input # requires Input or Binary mode"));
            }
            return read_input_field(g, &ch, length);
        }
        if op == "advanceField" {
            if !matches!(ch.mode.as_str(), "input" | "binary") {
                return Err(err(54, "Input # requires Input or Binary mode"));
            }
            let count = p.get("count").and_then(Json::as_u64).filter(|n| *n <= RECORD + 4).ok_or_else(|| err(5, "Invalid field count"))?;
            if ch.position.checked_add(count).is_none_or(|end| end > length + 1) {
                return Err(err(62, "Input past end of file"));
            }
            if let Some(c) = g.channels.get_mut(&n) {
                c.position += count;
            }
            return Ok(Json::Null);
        }
        if op == "seek" {
            if matches!(ch.mode.as_str(), "output" | "append") {
                return Err(err(54, "Sequential output cannot seek"));
            }
            let position =
                p.get("position").and_then(Json::as_u64).filter(|n| *n > 0 && *n <= LIMIT + 1).ok_or_else(|| err(63, "Bad record number"))?;
            if let Some(c) = g.channels.get_mut(&n) {
                c.position = position;
            }
            return Ok(Json::Null);
        }
        if op == "width" {
            let width = p.get("width").and_then(Json::as_u64).filter(|n| *n <= 255).ok_or_else(|| err(5, "Invalid line width"))? as u16;
            if let Some(c) = g.channels.get_mut(&n) {
                c.width = width;
            }
            return Ok(Json::Null);
        }
        let position = if matches!(op, "print" | "spc") && ch.mode == "append" {
            length + 1
        } else if p.get("position").is_none_or(Json::is_null) {
            ch.position
        } else {
            p.get("position").and_then(Json::as_u64).filter(|n| *n > 0).ok_or_else(|| err(63, "Bad record number"))?
        };
        let offset = if ch.random { position.checked_sub(1).and_then(|n| n.checked_mul(ch.len)) } else { position.checked_sub(1) }
            .filter(|n| *n <= LIMIT)
            .ok_or_else(|| err(63, "Bad file position"))?;
        if op == "read" {
            if !matches!(ch.mode.as_str(), "binary" | "random") {
                return Err(err(54, "Get requires Binary or Random mode"));
            }
            if !ch.read {
                return Err(err(54, "Channel is not readable"));
            }
            let access = ranges::access(&g.path, &ch.ranges, offset, length.saturating_sub(offset).min(if ch.random { ch.len } else { RECORD }))?;
            let available = access.available;
            let mut bytes = vec![0; available as usize];
            g.file.seek(SeekFrom::Start(offset)).and_then(|_| g.file.read_exact(&mut bytes)).map_err(|_| err(62, "Input past end of file"))?;
            return Ok(json!({"data":crate::io::base64_encode(&bytes),"position":position,"locked":access.blocked}));
        }
        let count = if matches!(op, "write" | "print" | "spc") {
            write_channel(g, n, op, &ch, p, offset, length)?
        } else if op == "advanceLine" {
            if ch.mode != "input" {
                return Err(err(54, "Bad file mode"));
            }
            let count = p.get("count").and_then(Json::as_u64).filter(|n| *n <= RECORD + 2).ok_or_else(|| err(5, "Invalid line count"))?;
            if ch.position.checked_add(count).is_none_or(|end| end > length + 1) {
                return Err(err(62, "Input past end of file"));
            }
            count
        } else if op == "advance" {
            p.get("count").and_then(Json::as_u64).filter(|n| *n <= RECORD).ok_or_else(|| err(5, "Invalid byte count"))?
        } else {
            return Err(err(5, "Unknown operation"));
        };
        let next = position.checked_add(if ch.random { 1 } else { count }).ok_or_else(|| err(63, "Bad file position"))?;
        if let Some(c) = g.channels.get_mut(&n) {
            c.position = next;
        }
        Ok(Json::Null)
    }

    /// `Open`: one channel on the authorized file, checked against every open channel of the
    /// same path in this process ([MS-VBAL] 5.4.5.1).
    fn open_channel(&mut self, uid: u64, p: &Json) -> R<Json> {
        let path =
            p.get("path").and_then(Json::as_str).filter(|s| s.len() <= 4096 && !s.contains('\0')).ok_or_else(|| err(52, "Invalid file path"))?;
        let mode = p.get("mode").and_then(Json::as_str).unwrap_or("");
        if !matches!(mode, "binary" | "random" | "input" | "output" | "append") {
            return Err(err(54, "Bad file mode"));
        }
        let lock = Lock::parse(p.get("lock").and_then(Json::as_str).unwrap_or("shared")).ok_or_else(|| err(5, "Invalid lock mode"))?;
        let sequential_write = matches!(mode, "output" | "append");
        // The implied access of the mode, or the requested one.
        let default = if mode == "input" {
            "read"
        } else if sequential_write {
            "write"
        } else {
            "readwrite"
        };
        let access = p.get("access").and_then(Json::as_str).unwrap_or(default);
        if mode == "input" && access != "read" || sequential_write && access != "write" {
            return Err(err(54, "Access conflicts with sequential mode"));
        }
        let read = matches!(access, "read" | "readwrite");
        let write = matches!(access, "write" | "readwrite");
        if !read && !write {
            return Err(err(5, "Invalid access mode"));
        }
        let n = p.get("number").and_then(Json::as_u64).filter(|n| (1..=511).contains(n)).ok_or_else(|| err(52, "Bad file number"))? as u16;
        // Every grant for the same file is checked against the new channel before it exists:
        // the requested locks are honored or refused with error 70, sequential write modes
        // keep their exclusive association with the path, and a number in use is error 55.
        let canonical = PathBuf::from(path).canonicalize().ok();
        for (other_uid, other) in &self.docs {
            if canonical.as_ref() != Some(&other.path) {
                continue;
            }
            if other_uid == &uid && other.channels.contains_key(&n) {
                return Err(err(55, "File already open"));
            }
            for c in other.channels.values() {
                if sequential_write || matches!(c.mode.as_str(), "output" | "append") {
                    return Err(err(55, "File already open"));
                }
                if c.lock.denies(read, write) || lock.denies(c.read, c.write) {
                    return Err(err(70, "Permission denied"));
                }
            }
        }
        let g = self.docs.get_mut(&uid).ok_or_else(|| err(70, "No file is authorized for this workbook"))?;
        // Use the capability's held handle, never reopen a workbook-supplied path.
        if canonical.as_ref() != Some(&g.path) {
            return Err(err(70, "Open must name the authorized file"));
        }
        if write && !g.writable {
            return Err(err(70, "Write access was not authorized"));
        }
        let random = mode == "random";
        let len = if random { p.get("length").and_then(Json::as_u64).unwrap_or(128) } else { 1 };
        if len == 0 || len > RECORD {
            return Err(err(59, "Bad record length"));
        }
        let lease = sharing::Lease::acquire(
            &g.path,
            sharing::Mode { read, write, deny_read: lock.denies(true, false), deny_write: lock.denies(false, true), sequential: sequential_write },
        )?;
        let first = g.channels.is_empty();
        if first && let Err(error) = g.lock_data(lock) {
            g.unlock();
            return Err(error);
        }
        // No channel is published until all fallible preparation succeeds. Existing
        // channels and locks are never upgraded/dropped to attempt another Open.
        let prepared = (|| {
            let mut position = 1;
            let mut column = 0;
            if mode == "append" {
                let length = g.file.metadata().map_err(|_| err(57, "Cannot inspect file"))?.len();
                if length > LIMIT {
                    return Err(err(7, "File exceeds 8 MiB"));
                }
                let mut bytes = vec![0; length as usize];
                g.file.seek(SeekFrom::Start(0)).and_then(|_| g.file.read_exact(&mut bytes)).map_err(|_| err(57, "Cannot inspect final line"))?;
                column = bytes.iter().rposition(|b| matches!(b, b'\r' | b'\n')).map_or(length, |i| length - i as u64 - 1);
                position = length + 1;
            }
            let channel =
                Channel { random, read, write, lock, width: 0, len, position, mode: mode.into(), column, _lease: lease, ranges: Vec::new() };
            // The last fallible step: File is unbuffered, so no flush is needed after
            // truncation. In particular, a refused OS/share lock cannot erase data.
            if mode == "output" {
                let access = ranges::access(&g.path, &[], 0, LIMIT)?;
                if access.blocked {
                    return Err(err(70, "Cannot truncate locked file bytes"));
                }
                g.file.set_len(0).map_err(|_| err(57, "Cannot truncate file"))?;
            }
            Ok(channel)
        })();
        match prepared {
            Ok(channel) => {
                g.channels.insert(n, channel);
            }
            Err(error) => {
                if first {
                    g.unlock();
                }
                return Err(error);
            }
        }
        Ok(Json::Null)
    }
}
#[cfg(test)]
#[path = "files/range_tests.rs"]
mod range_tests;
#[cfg(test)]
#[path = "files/regression_tests.rs"]
mod regression_tests;

impl Grant {
    fn lock_range(&self, lease: &mut ranges::Lease) -> R<()> {
        #[cfg(windows)]
        if !self.os_locked {
            // Open Lock Read Write already owns an exclusive native whole-file lock.
            craft_win32::vba::lock_file_region(&self.file, lease.start, lease.end - lease.start)
                .map_err(|_| err(70, "Cannot acquire native byte-range lock"))?;
            lease.native = true;
        }
        let _ = lease;
        Ok(())
    }
    fn release_ranges(&mut self, number: Option<u16>) -> R<()> {
        for (n, channel) in &mut self.channels {
            if number.is_none_or(|number| number == *n) {
                for lease in &mut channel.ranges {
                    release_range(&self.file, lease)?;
                }
            }
        }
        Ok(())
    }
    /// Release the OS advisory lock held on the handle.
    fn unlock(&mut self) {
        if self.os_locked {
            let _ = self.file.unlock();
            self.os_locked = false;
        }
    }
    /// Honor a foreign exclusive OS lock even for Shared. Exact VBA read/write denials
    /// use lifetime-held sharing leases, not a lossy flock shared/exclusive mapping.
    fn lock_data(&mut self, lock: Lock) -> R<()> {
        #[cfg(windows)]
        if lock != Lock::ReadWrite {
            // A whole-file shared probe must not reject Open because another channel
            // holds an exclusive byte range elsewhere in this file.
            return Ok(());
        }
        if lock == Lock::ReadWrite {
            self.file.try_lock().map_err(|_| err(70, "Cannot lock authorized file"))?;
        } else {
            self.file.try_lock_shared().map_err(|_| err(70, "Cannot lock authorized file"))?;
        }
        self.os_locked = true;
        Ok(())
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        // Native locks disappear when the data handle closes even if an explicit
        // unlock fails. Sidecar leases disappear with their channels as well.
        let _ = self.release_ranges(None);
    }
}

fn release_range(file: &File, lease: &mut ranges::Lease) -> R<()> {
    #[cfg(windows)]
    if lease.native {
        craft_win32::vba::unlock_file_region(file, lease.start, lease.end - lease.start)
            .map_err(|_| err(70, "Cannot release native byte-range lock"))?;
        lease.native = false;
    }
    let _ = (file, lease);
    Ok(())
}

/// Write one `Print #`/`Write #`/`Spc` payload at `offset`, returning the bytes written.
fn write_channel(g: &mut Grant, n: u16, op: &str, ch: &Channel, p: &Json, offset: u64, length: u64) -> R<u64> {
    if op == "write" && !matches!(ch.mode.as_str(), "binary" | "random")
        || matches!(op, "print" | "spc") && !matches!(ch.mode.as_str(), "output" | "append")
    {
        return Err(err(54, "Bad file mode for output"));
    }
    if !ch.write || !g.writable {
        return Err(err(70, "Channel is not writable"));
    }
    let bytes = if op == "spc" {
        let count = p.get("count").and_then(Json::as_u64).filter(|n| *n <= 32767).ok_or_else(|| err(5, "Invalid space count"))?;
        // [MS-VBAL] 5.4.5.8/5.4.5.9: the count wraps by modulo past the width; a count that
        // does not fit the rest of the line wraps to a new one first.
        let mut s = count;
        let mut out = Vec::new();
        if ch.width > 0 {
            if s > u64::from(ch.width) {
                s %= u64::from(ch.width);
            }
            let room = u64::from(ch.width).saturating_sub(ch.column);
            if s > room {
                s -= room;
                out.extend_from_slice(b"\r\n");
            }
        }
        out.extend(std::iter::repeat_n(b' ', s as usize));
        out
    } else {
        let text = p
            .get("data")
            .and_then(Json::as_str)
            .filter(|s| s.len() <= (RECORD as usize).div_ceil(3) * 4)
            .ok_or_else(|| err(7, "Record exceeds 1 MiB"))?;
        let bytes = crate::io::base64_decode(text).ok_or_else(|| err(5, "Invalid binary data"))?;
        if bytes.len() as u64 > RECORD || (ch.random && bytes.len() as u64 > ch.len) {
            return Err(err(59, "Bad record length"));
        }
        // Expression output wraps to a new line when the current line reaches the width
        // set by `Width #` ([MS-VBAL] 5.4.5.7).
        if op == "print" && p.get("wrap") == Some(&json!("chars")) && ch.width > 0 {
            let mut out = Vec::with_capacity(bytes.len());
            let mut column = ch.column;
            for byte in bytes {
                if matches!(byte, b'\r' | b'\n') {
                    out.push(byte);
                    column = 0;
                    continue;
                }
                if column >= u64::from(ch.width) {
                    out.extend_from_slice(b"\r\n");
                    column = 0;
                }
                out.push(byte);
                column = column.saturating_add(1);
            }
            out
        } else {
            bytes
        }
    };
    let end = offset
        .checked_add(if ch.random { ch.len } else { bytes.len() as u64 })
        .filter(|n| *n <= LIMIT)
        .ok_or_else(|| err(7, "File exceeds 8 MiB"))?;
    let access = ranges::access(&g.path, &ch.ranges, offset, end - offset)?;
    if access.blocked {
        return Err(err(70, "Write crosses a locked file range"));
    }
    g.file
        .seek(SeekFrom::Start(offset))
        .and_then(|_| g.file.write_all(&bytes))
        .and_then(|_| if length < end { g.file.set_len(end) } else { Ok(()) })
        .and_then(|_| g.file.flush())
        .map_err(|_| err(57, "File write failed"))?;
    if matches!(op, "print" | "spc")
        && let Some(c) = g.channels.get_mut(&n)
    {
        for byte in &bytes {
            if matches!(byte, b'\r' | b'\n') {
                c.column = 0;
            } else {
                c.column = c.column.saturating_add(1);
            }
        }
    }
    Ok(bytes.len() as u64)
}

/// Read one `Input #` field without advancing the cursor ([MS-VBAL] 5.4.5.10): leading
/// whitespace is discarded, a quoted string runs to its closing quote, a `#` literal to its
/// closing `#`, and an unquoted field to the next `,`, end of line or quote. The declared type
/// picks the value in the interpreter; only the position advances later.
fn read_input_field(g: &mut Grant, ch: &Channel, length: u64) -> R<Json> {
    let offset = ch.position.saturating_sub(1);
    if offset >= length {
        return Err(err(62, "Input past end of file"));
    }
    let access = ranges::access(&g.path, &ch.ranges, offset, (length - offset).min(RECORD))?;
    let available = access.available as usize;
    let mut bytes = vec![0; available];
    g.file.seek(SeekFrom::Start(offset)).and_then(|_| g.file.read_exact(&mut bytes)).map_err(|_| err(57, "File read failed"))?;
    let eof = offset + available as u64 == length;
    let incomplete = || {
        if access.blocked {
            err(70, "Field crosses a locked file range")
        } else if eof {
            err(62, "Input past end of file")
        } else {
            err(7, "Field exceeds 1 MiB")
        }
    };
    let mut i = 0;
    while i < available && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    if i == available {
        return Err(incomplete());
    }
    let (kind, start, end, mut consumed) = if bytes[i] == b'"' {
        let start = i + 1;
        let Some(end) = bytes[start..].iter().position(|b| *b == b'"').map(|j| start + j) else {
            return Err(incomplete());
        };
        ("quoted", start, end, end + 1)
    } else if bytes[i] == b'#' {
        let start = i + 1;
        let Some(end) = bytes[start..].iter().position(|b| *b == b'#').map(|j| start + j) else {
            return Err(incomplete());
        };
        ("literal", start, end, end + 1)
    } else {
        let end = bytes[i..].iter().position(|b| matches!(b, b',' | b'\r' | b'\n' | b'"')).map_or(available, |j| i + j);
        if end == available {
            return Err(incomplete());
        }
        ("text", i, end, end)
    };
    // A delimiter comma after the field is consumed with it.
    let delimiter = match kind {
        "text" => bytes.get(end),
        _ => bytes.get(end + 1),
    };
    if delimiter == Some(&b',') {
        consumed += 1;
    }
    Ok(json!({"kind":kind,"data":crate::io::base64_encode(&bytes[start..end]),"consumed":consumed}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grants_obey_automation_roots_and_denials_preserve_the_previous_grant() {
        let dir = tempfile::tempdir().unwrap();
        let allowed = dir.path().join("allowed");
        std::fs::create_dir(&allowed).unwrap();
        let inside = allowed.join("inside.bin");
        let outside = dir.path().join("outside.bin");
        let created = dir.path().join("created.bin");
        std::fs::write(&inside, [1, 2]).unwrap();
        std::fs::write(&outside, [3, 4]).unwrap();
        let roots = crate::file_access::AutomationRoots::new(Some(&allowed), Some(&allowed)).unwrap();
        crate::file_access::confine(roots.as_ref(), || {
            let mut state = State::default();
            state.configure(1, &json!({"path":inside,"writable":true})).unwrap();
            for request in [json!({"path":outside}), json!({"path":outside,"writable":true}), json!({"path":created,"writable":true,"create":true})] {
                assert_eq!(state.configure(1, &request).unwrap_err().0, 70);
                assert_eq!(state.status(1)["path"], json!(inside.canonicalize().unwrap()));
            }
            assert!(!created.exists());
            assert!(state.call(1, &json!({"op":"open","number":1,"mode":"binary","path":inside})).is_null());
        });
    }

    #[test]
    fn capabilities_are_exact_readonly_scoped_and_revocable() {
        let path = std::env::temp_dir().join(format!("gridcraft-file-read-{}.bin", std::process::id()));
        std::fs::write(&path, [1, 2, 3]).unwrap();
        let mut s = State::default();
        s.configure(1, &json!({"path":path})).unwrap();
        assert_eq!(s.call(2, &json!({"op":"open","number":1,"mode":"binary","path":path}))["error"]["number"], 70);
        assert_eq!(s.call(1, &json!({"op":"open","number":1,"mode":"binary","path":path.with_extension("other")}))["error"]["number"], 70);
        assert_eq!(s.call(1, &json!({"op":"open","number":1,"mode":"binary","path":path}))["error"]["number"], 70);
        assert!(s.call(1, &json!({"op":"open","number":1,"mode":"binary","access":"read","path":path})).is_null());
        assert_eq!(s.call(1, &json!({"op":"write","number":1,"data":"AA=="}))["error"]["number"], 70);
        assert_eq!(s.call(1, &json!({"op":"read","number":1}))["data"], "AQID");
        s.reset(1);
        assert_eq!(s.call(1, &json!({"op":"info","number":1}))["error"]["number"], 52);
        s.close(1);
        assert_eq!(s.status(1)["configured"], false);
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn random_records_pad_and_hostile_offsets_cannot_grow_files() {
        let path = std::env::temp_dir().join(format!("gridcraft-file-random-{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut s = State::default();
        s.configure(1, &json!({"path":path,"writable":true,"create":true})).unwrap();
        assert!(s.call(1, &json!({"op":"open","number":1,"mode":"random","length":16,"path":path})).is_null());
        assert!(s.call(1, &json!({"op":"write","number":1,"position":2,"data":"AQID"})).is_null());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 32);
        assert_eq!(s.call(1, &json!({"op":"info","number":1}))["position"], 3);
        assert_eq!(s.call(1, &json!({"op":"write","number":1,"position":i64::MAX,"data":"AA=="}))["error"]["number"], 63);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 32);
        s.close(1);
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod text_tests {
    use super::*;
    fn path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("gridcraft-text-{name}-{}.txt", std::process::id()))
    }
    fn decode(v: &Json) -> String {
        String::from_utf8(crate::io::base64_decode(v["data"].as_str().unwrap_or("")).unwrap_or_default()).unwrap_or_default()
    }
    #[test]
    fn input_fields_read_quoted_literals_text_and_stop_at_eof() {
        let path = path("input");
        let mut state = State::default();
        state.configure(1, &json!({"path":path,"writable":true,"create":true})).unwrap();
        let content = b"\"Hello\",234,#TRUE#,#NULL#,#ERROR 2001#,\"a,b\",#1900-01-01 06:00:00#,\r\n";
        let result = state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"output"}));
        assert!(result.is_null(), "{result}");
        assert!(state.call(1, &json!({"op":"print","number":1,"data":crate::io::base64_encode(content)})).is_null());
        state.call(1, &json!({"op":"close","number":1}));
        assert!(state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"input"})).is_null());
        let expected = [
            ("quoted", "Hello", 8u64),
            ("text", "234", 4),
            ("literal", "TRUE", 7),
            ("literal", "NULL", 7),
            ("literal", "ERROR 2001", 13),
            ("quoted", "a,b", 6),
            ("literal", "1900-01-01 06:00:00", 22),
        ];
        for (kind, text, consumed) in expected {
            let field = state.call(1, &json!({"op":"field","number":1}));
            // A peek does not advance: reading again returns the same field.
            assert_eq!(state.call(1, &json!({"op":"field","number":1})), field);
            assert_eq!(field["kind"], kind, "{kind}");
            assert_eq!(decode(&field), text, "{kind}");
            assert_eq!(field["consumed"], consumed, "{kind}");
            assert!(state.call(1, &json!({"op":"advanceField","number":1,"count":field["consumed"]})).is_null());
        }
        assert_eq!(state.call(1, &json!({"op":"field","number":1}))["error"]["number"], 62);
        state.close(1);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn input_fields_empty_unterminated_and_oversize_are_refused_or_error() {
        let file = path("edges");
        std::fs::write(&file, b"a,,b\r\n").unwrap();
        let mut state = State::default();
        state.configure(1, &json!({"path":file})).unwrap();
        assert!(state.call(1, &json!({"op":"open","number":1,"path":file,"mode":"input"})).is_null());
        let field = state.call(1, &json!({"op":"field","number":1}));
        assert_eq!(field["kind"], "text");
        assert_eq!(decode(&field), "a");
        assert_eq!(field["consumed"], 2);
        state.call(1, &json!({"op":"advanceField","number":1,"count":field["consumed"]}));
        let field = state.call(1, &json!({"op":"field","number":1}));
        assert_eq!(field["kind"], "text");
        assert_eq!(decode(&field), "");
        assert_eq!(field["consumed"], 1);
        state.call(1, &json!({"op":"advanceField","number":1,"count":1}));
        let field = state.call(1, &json!({"op":"field","number":1}));
        assert_eq!(decode(&field), "b");
        assert_eq!(field["consumed"], 1);
        state.call(1, &json!({"op":"advanceField","number":1,"count":1}));
        assert_eq!(state.call(1, &json!({"op":"advanceField","number":1,"count":9}))["error"]["number"], 62);
        assert_eq!(state.call(1, &json!({"op":"field","number":1}))["error"]["number"], 62);
        state.close(1);
        for (name, bytes, number) in [("unterminated-quote", b"\"abc".as_slice(), 62), ("unterminated-literal", b"#NULL".as_slice(), 62)] {
            let file = path(name);
            std::fs::write(&file, bytes).unwrap();
            let mut state = State::default();
            state.configure(1, &json!({"path":file})).unwrap();
            assert!(state.call(1, &json!({"op":"open","number":1,"path":file,"mode":"input"})).is_null());
            assert_eq!(state.call(1, &json!({"op":"field","number":1}))["error"]["number"], number, "{name}");
            state.close(1);
            std::fs::remove_file(file).unwrap();
        }
        let oversize = path("oversize");
        std::fs::write(&oversize, vec![b'a'; (RECORD + 1024) as usize]).unwrap();
        let mut state = State::default();
        state.configure(1, &json!({"path":oversize})).unwrap();
        assert!(state.call(1, &json!({"op":"open","number":1,"path":oversize,"mode":"input"})).is_null());
        assert_eq!(state.call(1, &json!({"op":"field","number":1}))["error"]["number"], 7);
        state.close(1);
        std::fs::remove_file(oversize).unwrap();
    }
    #[test]
    fn width_wraps_print_expressions_and_spc_per_channel() {
        let path = path("width");
        let mut state = State::default();
        state.configure(1, &json!({"path":path,"writable":true,"create":true})).unwrap();
        let result = state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"output"}));
        assert!(result.is_null(), "{result}");
        // An invalid width is refused before touching the channel.
        assert_eq!(state.call(1, &json!({"op":"width","number":1,"width":256}))["error"]["number"], 5);
        assert!(state.call(1, &json!({"op":"width","number":1,"width":5})).is_null());
        assert_eq!(state.call(1, &json!({"op":"info","number":1}))["width"], 5);
        // Wrapped expression output: a new line starts when the current one reaches the width.
        assert!(state.call(1, &json!({"op":"print","number":1,"data":crate::io::base64_encode(b"0123456789"),"wrap":"chars"})).is_null());
        assert_eq!(state.call(1, &json!({"op":"info","number":1}))["column"], 5);
        // Spc(3) cannot fit after a full line: it wraps, keeping the remainder.
        assert!(state.call(1, &json!({"op":"spc","number":1,"count":3})).is_null());
        assert_eq!(state.call(1, &json!({"op":"info","number":1}))["column"], 3);
        // Spc(7) reduces by modulo to 2, which fits the remaining room exactly.
        assert!(state.call(1, &json!({"op":"spc","number":1,"count":7})).is_null());
        assert_eq!(state.call(1, &json!({"op":"info","number":1}))["column"], 5);
        assert!(state.call(1, &json!({"op":"print","number":1,"data":crate::io::base64_encode(b"xy"),"wrap":"chars"})).is_null());
        state.call(1, &json!({"op":"close","number":1}));
        assert_eq!(std::fs::read(&path).unwrap(), b"01234\r\n56789\r\n     \r\nxy");
        state.close(1);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn open_locks_conflict_are_enforced_and_hold_real_os_locks() {
        let path = path("locks");
        std::fs::write(&path, b"data").unwrap();
        let mut state = State::default();
        state.configure(1, &json!({"path":path,"writable":true})).unwrap();
        state.configure(2, &json!({"path":path,"writable":true})).unwrap();
        // Lock Read Write denies every other open of the same path in this process.
        assert!(state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"binary","lock":"lockreadwrite"})).is_null());
        assert_eq!(state.call(1, &json!({"op":"open","number":2,"path":path,"mode":"input"}))["error"]["number"], 70);
        assert_eq!(state.call(2, &json!({"op":"open","number":1,"path":path,"mode":"input"}))["error"]["number"], 70);
        // The OS advisory lock is really held: a second handle in this test cannot take it.
        let probe = File::options().read(true).write(true).open(&path).unwrap();
        assert!(probe.try_lock().is_err());
        state.call(1, &json!({"op":"close","number":1}));
        assert!(probe.try_lock().is_ok());
        probe.unlock().unwrap();
        // Lock Write denies reads; the default and Shared do not.
        assert!(state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"input","lock":"lockwrite"})).is_null());
        assert!(state.call(1, &json!({"op":"open","number":2,"path":path,"mode":"input"})).is_null());
        assert_eq!(state.call(1, &json!({"op":"open","number":3,"path":path,"mode":"binary","access":"write"}))["error"]["number"], 70);
        state.call(1, &json!({"op":"close","all":true}));
        assert!(state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"input"})).is_null());
        assert!(state.call(1, &json!({"op":"open","number":2,"path":path,"mode":"input","lock":"shared"})).is_null());
        // Sequential write modes keep their exclusive association with the path, across grants.
        assert_eq!(state.call(1, &json!({"op":"open","number":3,"path":path,"mode":"output"}))["error"]["number"], 55);
        state.call(1, &json!({"op":"close","all":true}));
        let result = state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"output"}));
        assert!(result.is_null(), "{result}");
        assert_eq!(state.call(2, &json!({"op":"open","number":1,"path":path,"mode":"output"}))["error"]["number"], 55);
        state.close(1);
        state.close(2);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn output_truncates_and_append_preserves_contents_and_column() {
        let path = path("append");
        std::fs::write(&path, b"old contents").unwrap();
        let mut state = State::default();
        state.configure(1, &json!({"path":path,"writable":true})).unwrap();
        let result = state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"output"}));
        assert!(result.is_null(), "{result}");
        assert_eq!(std::fs::read(&path).unwrap(), b"");
        assert!(state.call(1, &json!({"op":"print","number":1,"data":crate::io::base64_encode(b"abc")})).is_null());
        assert_eq!(state.call(1, &json!({"op":"info","number":1}))["column"], 3);
        state.call(1, &json!({"op":"close","number":1}));
        assert!(state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"append"})).is_null());
        assert_eq!(state.call(1, &json!({"op":"info","number":1}))["column"], 3);
        assert!(state.call(1, &json!({"op":"print","number":1,"data":crate::io::base64_encode(b"d\r\n")})).is_null());
        assert_eq!(std::fs::read(&path).unwrap(), b"abcd\r\n");
        assert_eq!(state.call(1, &json!({"op":"info","number":1}))["column"], 0);
        state.close(1);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn line_reads_crlf_cr_blank_lines_final_fragment_and_eof_without_implicit_advance() {
        let path = path("line");
        std::fs::write(&path, b"one\r\rtwo\r\nlast").unwrap();
        let mut state = State::default();
        state.configure(1, &json!({"path":path})).unwrap();
        assert!(state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"input"})).is_null());
        for expected in ["one", "", "two", "last"] {
            let line = state.call(1, &json!({"op":"line","number":1}));
            assert_eq!(crate::io::base64_decode(line["data"].as_str().unwrap()).unwrap(), expected.as_bytes());
            assert_eq!(state.call(1, &json!({"op":"line","number":1})), line);
            assert!(state.call(1, &json!({"op":"advanceLine","number":1,"count":line["count"]})).is_null());
        }
        assert_eq!(state.call(1, &json!({"op":"line","number":1}))["error"]["number"], 62);
        state.close(1);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn sequential_modes_enforce_existing_capabilities_and_do_not_truncate_on_denial() {
        let path = path("auth");
        std::fs::write(&path, b"keep").unwrap();
        let mut state = State::default();
        state.configure(1, &json!({"path":path})).unwrap();
        assert_eq!(state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"output"}))["error"]["number"], 70);
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
        assert!(state.call(1, &json!({"op":"open","number":1,"path":path,"mode":"input"})).is_null());
        assert_eq!(state.call(1, &json!({"op":"print","number":1,"data":"YQ=="}))["error"]["number"], 54);
        assert_eq!(state.call(1, &json!({"op":"read","number":1}))["error"]["number"], 54);
        assert_eq!(state.call(2, &json!({"op":"line","number":1}))["error"]["number"], 70);
        state.close(1);
        std::fs::remove_file(path).unwrap();
    }
}
