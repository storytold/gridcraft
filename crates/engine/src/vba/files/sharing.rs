//! Cooperative sharing leases. Empty sidecar files encode access/deny modes; OS locks,
//! not PIDs or persistent records, determine which leases are alive after a crash.
use super::{R, err};
use std::{
    fs::{DirBuilder, File, OpenOptions, TryLockError},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy)]
pub(super) struct Mode {
    pub read: bool,
    pub write: bool,
    pub deny_read: bool,
    pub deny_write: bool,
    pub sequential: bool,
}
impl Mode {
    fn bits(self) -> u8 {
        u8::from(self.read)
            | u8::from(self.write) << 1
            | u8::from(self.deny_read) << 2
            | u8::from(self.deny_write) << 3
            | u8::from(self.sequential) << 4
    }
    fn conflict(self, other: u8) -> Option<i32> {
        if self.sequential || other & 16 != 0 {
            Some(55)
        } else if self.read && other & 4 != 0 || self.write && other & 8 != 0 || self.deny_read && other & 1 != 0 || self.deny_write && other & 2 != 0
        {
            Some(70)
        } else {
            None
        }
    }
}

#[derive(Clone)]
pub(super) struct Lease {
    // Cloning a channel must not release its sharing lease during an I/O request.
    _file: Arc<LeaseFile>,
}

/// A lease is owned by its channel/request references, not by descriptors briefly
/// inherited while another thread spawns a process.
pub(super) struct LeaseFile(pub(super) File);
impl std::ops::Deref for LeaseFile {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0
    }
}
impl Drop for LeaseFile {
    fn drop(&mut self) {
        // Unix flock locks survive close while a dup/fork reference to the same
        // open-file description remains. Release on the last local Arc owner;
        // channel clones still keep the lease alive until their I/O has finished.
        #[cfg(unix)]
        let _ = self.0.unlock();
    }
}
impl Lease {
    pub fn acquire(path: &Path, mode: Mode) -> R<Self> {
        let directory = directory(path)?;
        let gate = sidecar(&directory.join("gate"), true)?.ok_or_else(|| err(70, "Cannot open sharing gate"))?;
        // Never block indefinitely on a busy or unresponsive filesystem. Serializing
        // inspection and registration prevents two incompatible opens from both winning.
        let mut acquired = false;
        for _ in 0..64 {
            match gate.try_lock() {
                Ok(()) => {
                    acquired = true;
                    break;
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(1)),
                Err(_) => return Err(err(70, "Cannot lock sharing gate")),
            }
        }
        if !acquired {
            return Err(err(70, "File sharing gate is busy"));
        }
        for bits in 1..32 {
            if bits & 3 == 0 {
                continue;
            }
            let Some(number) = mode.conflict(bits) else { continue };
            let Some(probe) = sidecar(&directory.join(format!("mode-{bits:02}")), false)? else { continue };
            match probe.try_lock() {
                Ok(()) => {} // No live lease of this conflicting mode. Closing releases the probe.
                Err(TryLockError::WouldBlock) => {
                    // A request clone or a concurrently spawned child can briefly retain
                    // a closing lease. Allow bounded handover, without waiting forever
                    // on a genuinely live incompatible channel.
                    let mut released = false;
                    for _ in 0..64 {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                        match probe.try_lock() {
                            Ok(()) => {
                                released = true;
                                break;
                            }
                            Err(TryLockError::WouldBlock) => {}
                            Err(_) => return Err(err(70, "Cannot inspect file sharing lease")),
                        }
                    }
                    if !released {
                        return Err(err(number, "File sharing conflicts with an open channel"));
                    }
                }
                Err(_) => return Err(err(70, "Cannot inspect file sharing lease")),
            }
        }
        let file = sidecar(&directory.join(format!("mode-{:02}", mode.bits())), true)?.ok_or_else(|| err(70, "Cannot open file sharing lease"))?;
        file.try_lock_shared().map_err(|_| err(70, "Cannot acquire file sharing lease"))?;
        // Drop the gate only after publishing the lifetime-held shared lock. Sidecars
        // must never be unlinked on close: that would allow locks on different inodes.
        Ok(Self { _file: Arc::new(LeaseFile(file)) })
    }
}

pub(super) fn directory(path: &Path) -> R<PathBuf> {
    // Stable across processes/toolchains, unlike DefaultHasher. These hashes are only
    // namespace keys, not authentication. A collision conservatively shares restrictions.
    let mut a = 0xcbf29ce484222325u64;
    let mut b = 0x84222325cbf29ce4u64;
    for byte in path.as_os_str().as_encoded_bytes() {
        a = (a ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
        b = (b ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
    }
    // Separate private registries by the effective account, even with a shared HOME.
    #[cfg(unix)]
    let uid = rustix::process::geteuid().as_raw();
    #[cfg(unix)]
    let directory = account_directory(uid, a, b);
    #[cfg(not(unix))]
    let directory = std::env::temp_dir().join(format!("gridcraft-vba-sharing-v1-{a:016x}{b:016x}"));
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = DirBuilder::new();
    match builder.create(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(_) => return Err(err(70, "Cannot create file sharing directory")),
    }
    let meta = std::fs::symlink_metadata(&directory).map_err(|_| err(70, "Cannot inspect file sharing directory"))?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(err(70, "Invalid file sharing directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if meta.uid() != uid || meta.permissions().mode() & 0o077 != 0 {
            return Err(err(70, "File sharing directory is not private"));
        }
    }
    Ok(directory)
}

pub(super) fn sidecar(path: &Path, create: bool) -> R<Option<File>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => return Err(err(70, "Invalid file sharing sidecar")),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if !create {
                return Ok(None);
            }
        }
        Err(_) => return Err(err(70, "Cannot inspect file sharing sidecar")),
        _ => {}
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(path)
        .map_err(|_| err(70, "Cannot open file sharing sidecar"))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(err(70, "Invalid file sharing sidecar"));
    }
    Ok(Some(file))
}

#[cfg(unix)]
fn account_directory(uid: u32, a: u64, b: u64) -> PathBuf {
    std::env::temp_dir().join(format!("gridcraft-vba-sharing-v2-{uid}-{a:016x}{b:016x}"))
}

#[cfg(all(test, unix))]
#[test]
fn shared_temp_directory_separates_distinct_unix_accounts() {
    assert_ne!(account_directory(1001, 10, 20), account_directory(1002, 10, 20));
    let workspace = tempfile::tempdir().unwrap();
    let file = workspace.path().join("synthetic.bin");
    let registry = directory(&file).unwrap();
    assert_eq!(directory(&file).unwrap(), registry);
    std::fs::remove_dir(registry).unwrap();
}
