//! `--allow-commands LIST|@FILE`: the commands a headless agent session may run.
//!
//! The list is read and checked at startup, so a bad list is an error and never a server that runs
//! unconfined or with a truncated list. The parse itself is [`gridcraft_engine::automation`]; this
//! module owns the two things a list can come from: the text on the command line, and a file.

use gridcraft_engine::automation::{CommandAllowlist, MAX_LIST_BYTES};

/// The command list `spec` names: the list itself, or `@FILE` holding one (ids, `group.*`, `#`
/// comments, separated by commas, spaces or new lines). Any problem is an error.
pub(crate) fn command_list(spec: &str) -> Result<CommandAllowlist, String> {
    let text = match spec.strip_prefix('@') {
        Some(path) => read_list_file(path, MAX_LIST_BYTES)?,
        None => spec.to_string(),
    };
    CommandAllowlist::parse(&text).map_err(|e| format!("--allow-commands: {e}"))
}

/// The text of an `@FILE` command list, at most `max` bytes. Only a regular file (or a link to one)
/// is read: a pipe, socket or device (`/dev/zero`, a FIFO that sends a short list and stays open)
/// found at the first check is refused before it is opened, since opening or reading it could block
/// startup forever. The check and the open are not atomic: another program that swaps a FIFO in
/// between can still make the open wait for a writer (the same check-then-open race as the
/// automation roots). The read itself stops after `max + 1` bytes, whatever the file's metadata
/// says, so a file that grows while it is read can't make startup read on; anything longer than
/// `max` is refused, never cut short.
fn read_list_file(path: &str, max: usize) -> Result<String, String> {
    use std::io::Read;
    let not_regular = || format!("--allow-commands: {path} is not a regular file");
    let cannot_read = |e: std::io::Error| format!("--allow-commands: {path}: {e}");
    if !std::fs::metadata(path).map_err(cannot_read)?.is_file() {
        return Err(not_regular());
    }
    let file = std::fs::File::open(path).map_err(cannot_read)?;
    // Checked again on the opened file: a path swapped after the first look for a device or other
    // non-regular file that opened without waiting is refused here, before any read.
    if !file.metadata().map_err(cannot_read)?.is_file() {
        return Err(not_regular());
    }
    let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes).map_err(cannot_read)?;
    if bytes.len() > max {
        return Err(format!("--allow-commands: {path} is too long (more than {max} bytes)"));
    }
    String::from_utf8(bytes).map_err(|_| format!("--allow-commands: {path} is not UTF-8 text"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty folder for one test.
    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gridcraft-allowlist-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A list given inline is parsed; a list that is empty or has a typo is an error at startup.
    #[test]
    fn an_inline_list_is_parsed_and_typos_are_refused() {
        let list = command_list("home.*, cell.set").unwrap();
        assert!(list.allows("home.bold") && list.allows("cell.set") && !list.allows("file.open"));
        assert!(command_list("").is_err());
        assert!(command_list("cell.sett").unwrap_err().contains("unknown command"));
    }

    /// An `@FILE` list is read up to its limit; one byte more, non-UTF-8 text or a folder is refused.
    #[test]
    fn a_list_file_is_read_up_to_its_limit_and_no_further() {
        let dir = scratch("limit");
        let at = |name: &str, text: &str| {
            let path = dir.join(name);
            std::fs::write(&path, text).unwrap();
            path.to_string_lossy().into_owned()
        };
        assert_eq!(read_list_file(&at("exact", "home.*\ncell"), 11).unwrap(), "home.*\ncell");
        assert!(read_list_file(&at("long", "home.*\ncell."), 11).unwrap_err().contains("too long"));
        std::fs::write(dir.join("latin1"), [b'c', b'a', b'f', 0xE9]).unwrap();
        assert!(read_list_file(&dir.join("latin1").to_string_lossy(), 11).unwrap_err().contains("not UTF-8"));
        assert!(read_list_file(&dir.join("missing").to_string_lossy(), 11).is_err());
        assert!(read_list_file(&dir.to_string_lossy(), 11).unwrap_err().contains("not a regular file"));
        let limit = MAX_LIST_BYTES;
        assert!(read_list_file(&at("over", &"#".repeat(limit + 1)), limit).unwrap_err().contains("too long"));
        let list = command_list(&format!("@{}", at("file-list", "home.*\n# saving\nfile.save\n"))).unwrap();
        assert!(list.allows("home.bold") && list.allows("file.save") && !list.allows("file.open"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Devices and FIFOs are refused before they are opened; a link to a regular file still reads.
    #[cfg(unix)]
    #[test]
    fn streams_and_devices_are_refused_before_they_are_opened() {
        let limit = MAX_LIST_BYTES;
        assert!(read_list_file("/dev/zero", limit).unwrap_err().contains("not a regular file"));
        // A FIFO with no writer: opening it would block for good. The test would hang if it were.
        let dir = scratch("fifo");
        let fifo = dir.join("list");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success()), "mkfifo");
        assert!(read_list_file(&fifo.to_string_lossy(), limit).unwrap_err().contains("not a regular file"));
        // A link to a regular file is still a regular file.
        std::fs::write(dir.join("real"), "home.bold").unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        assert_eq!(read_list_file(&dir.join("link").to_string_lossy(), limit).unwrap(), "home.bold");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
