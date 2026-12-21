//! Script records and their folder: one JSON file per script under the application's settings
//! folder. An id is always `[a-z0-9-]`, so a name can never point the store outside its folder.

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::syntax;
use crate::{MAX_ID_LEN, MAX_SCRIPTS};

/// One saved Office Script.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptRecord {
    pub id: String,
    pub name: String,
    pub code: String,
    /// Milliseconds since the Unix epoch.
    pub created: u64,
    /// Milliseconds since the Unix epoch.
    pub modified: u64,
    /// The revision checks compare: the modified time for a JSON record, a content hash for an
    /// interchange file. Zero on old records, which then use `modified`.
    #[serde(default)]
    pub revision: u64,
    /// The `.osts` fields (everything but the body), when the script came from or has been
    /// exported to an Office Scripts file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osts: Option<crate::osts::OstsMeta>,
    /// [`list`](ScriptStore::list) read this record from an `.osts` file in the folder, not from a
    /// `.json` record of ours. Not saved: the file is the record's source.
    #[serde(skip)]
    osts_file: bool,
}

impl ScriptRecord {
    /// The revision a Save/Export precondition compares: a nonzero content revision, or the
    /// legacy `modified` timestamp when an old record has none.
    pub fn revision_token(&self) -> u64 {
        if self.revision != 0 { self.revision } else { self.modified }
    }

    /// A record for a new script.
    pub fn new(id: impl Into<String>, name: impl Into<String>, code: impl Into<String>, now: u64) -> Self {
        ScriptRecord { id: id.into(), name: name.into(), code: code.into(), created: now, modified: now, revision: now, osts: None, osts_file: false }
    }
}

/// Why a store operation failed.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the scripts folder is not available")]
    NoFolder,
    #[error("{0}")]
    InvalidId(String),
    #[error("there is no script with id `{0}`")]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Syntax(#[from] crate::SyntaxError),
    #[error("the scripts folder cannot be read: {0}")]
    Io(#[from] std::io::Error),
    #[error("a script file is damaged: {0}")]
    Damaged(String),
}

impl fmt::Debug for ScriptRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptRecord")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("code", &format_args!("{} chars", self.code.chars().count()))
            .field("created", &self.created)
            .field("modified", &self.modified)
            .finish()
    }
}

/// The folder scripts live in. Every path the store touches is `<root>/<id>.json` with an id
/// this module produced or validated, never a name or a caller's string as a path.
#[derive(Clone, Debug)]
pub struct ScriptStore {
    root: PathBuf,
    folder: Folder,
}

/// Where a store's reads and writes go. An ordinary store uses `root`; a confined store holds the
/// scripts folder opened relative to the automation root, so a later symlink swap of the checked
/// pathname cannot redirect it.
#[derive(Clone, Debug)]
enum Folder {
    Path,
    #[cfg(not(target_arch = "wasm32"))]
    Pinned(std::sync::Arc<cap_std::fs::Dir>),
    /// A confined read of a scripts folder that does not exist yet: nothing is listed or loaded.
    #[cfg(not(target_arch = "wasm32"))]
    Absent,
}

impl ScriptStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        ScriptStore { root: root.into(), folder: Folder::Path }
    }

    /// A store whose reads and writes go through `dir`, the scripts folder opened relative to
    /// the retained automation root. `None` is a read of a folder that does not exist yet.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn pinned(root: impl Into<PathBuf>, dir: Option<cap_std::fs::Dir>) -> Self {
        let folder = match dir {
            Some(dir) => Folder::Pinned(std::sync::Arc::new(dir)),
            None => Folder::Absent,
        };
        ScriptStore { root: root.into(), folder }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn name_for(id: &str) -> Result<PathBuf, StoreError> {
        if !valid_id(id) {
            return Err(StoreError::InvalidId(format!("`{id}` is not a script id")));
        }
        Ok(PathBuf::from(format!("{id}.json")))
    }

    fn open_at(&self, name: &Path) -> std::io::Result<std::fs::File> {
        match &self.folder {
            #[cfg(not(target_arch = "wasm32"))]
            Folder::Pinned(dir) => open_regular_in(dir, name),
            #[cfg(not(target_arch = "wasm32"))]
            Folder::Absent => Err(std::io::ErrorKind::NotFound.into()),
            Folder::Path => open_regular(&self.root.join(name)),
        }
    }

    fn exists_at(&self, name: &Path) -> bool {
        match &self.folder {
            #[cfg(not(target_arch = "wasm32"))]
            Folder::Pinned(dir) => dir.metadata(name).is_ok(),
            #[cfg(not(target_arch = "wasm32"))]
            Folder::Absent => false,
            Folder::Path => self.root.join(name).exists(),
        }
    }

    fn remove_at(&self, name: &Path) -> std::io::Result<()> {
        match &self.folder {
            #[cfg(not(target_arch = "wasm32"))]
            Folder::Pinned(dir) => dir.remove_file(name),
            #[cfg(not(target_arch = "wasm32"))]
            Folder::Absent => Err(std::io::ErrorKind::NotFound.into()),
            Folder::Path => std::fs::remove_file(self.root.join(name)),
        }
    }

    /// Serializes saves across desktop and CLI processes on this folder. The file persists;
    /// the OS advisory lock on it is released when the holder closes it or exits, so a crashed
    /// save leaves no stale lock and no process deletes another's lock.
    #[cfg(not(target_arch = "wasm32"))]
    fn lock(&self) -> Result<StoreLock, StoreError> {
        use std::time::Duration;
        const NAME: &str = ".gridcraft-scripts.lock";
        let file = self.lock_file(NAME)?;
        for _ in 0..500 {
            match file.try_lock() {
                Ok(()) => return Ok(StoreLock { _file: file }),
                Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
                Err(std::fs::TryLockError::Error(e)) => return Err(StoreError::Io(e)),
            }
        }
        // Bounded: a holder that is paused must not block the pane's synchronous save forever.
        // The persistent lock file is left alone; its OS lock is the only authority.
        Err(StoreError::Io(std::io::Error::new(std::io::ErrorKind::WouldBlock, "another save is still in progress")))
    }

    /// Opens (or creates) the persistent lock file without following a link at that name: a
    /// symlinked lock could otherwise create or lock a file outside the scripts folder.
    #[cfg(not(target_arch = "wasm32"))]
    fn lock_file(&self, name: &str) -> Result<std::fs::File, StoreError> {
        match &self.folder {
            Folder::Pinned(dir) => {
                if dir.symlink_metadata(name).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err(StoreError::Invalid(format!("the save lock `{name}` is a symlink")));
                }
                let mut options = cap_std::fs::OpenOptions::new();
                options.read(true).write(true).create(true);
                // No-follow at the open itself: the metadata check above and this open are two
                // operations, and an in-folder link swapped between them would lock its target.
                #[cfg(unix)]
                {
                    use cap_std::fs::OpenOptionsExt;
                    options.custom_flags(libc::O_NOFOLLOW);
                }
                Ok(dir.open_with(name, &options).map_err(StoreError::Io)?.into_std())
            }
            Folder::Absent => Err(StoreError::NoFolder),
            Folder::Path => {
                let path = self.root.join(name);
                if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err(StoreError::Invalid(format!("the save lock `{name}` is a symlink")));
                }
                let mut options = std::fs::OpenOptions::new();
                options.read(true).write(true).create(true).truncate(false);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.custom_flags(libc::O_NOFOLLOW);
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::OpenOptionsExt;
                    // FILE_FLAG_OPEN_REPARSE_POINT: never follow a link placed at the lock name.
                    options.custom_flags(0x0020_0000);
                }
                Ok(options.open(&path)?)
            }
        }
    }

    /// The folder's entry names, without following symlinks; `.json` and `.osts` both scan this.
    fn entry_names(&self) -> Result<Vec<PathBuf>, StoreError> {
        match &self.folder {
            #[cfg(not(target_arch = "wasm32"))]
            Folder::Absent => Ok(Vec::new()),
            #[cfg(not(target_arch = "wasm32"))]
            Folder::Pinned(dir) => {
                let entries = match dir.entries() {
                    Ok(d) => d,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
                    Err(e) => return Err(StoreError::Io(e)),
                };
                let mut names = Vec::new();
                for entry in entries {
                    let entry = entry.map_err(StoreError::Io)?;
                    // A symlink in a synced folder could point the list (and a run) at any readable file.
                    if entry.file_type().map_err(StoreError::Io)?.is_symlink() {
                        log::warn!("ignoring symlinked script entry: {}", self.root.join(entry.file_name()).display());
                        continue;
                    }
                    names.push(PathBuf::from(entry.file_name()));
                }
                Ok(names)
            }
            Folder::Path => {
                let dir = match std::fs::read_dir(&self.root) {
                    Ok(d) => d,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
                    Err(e) => return Err(StoreError::Io(e)),
                };
                let mut names = Vec::new();
                for entry in dir {
                    let entry = entry.map_err(StoreError::Io)?;
                    if entry.file_type().map_err(StoreError::Io)?.is_symlink() {
                        log::warn!("ignoring symlinked script entry: {}", entry.path().display());
                        continue;
                    }
                    names.push(PathBuf::from(entry.file_name()));
                }
                Ok(names)
            }
        }
    }

    /// Every readable script, by name. A damaged file is left out (and logged) rather than
    /// making the whole list fail: one bad file must not hide the person's other scripts. A
    /// folder that cannot be read is an error, not an empty list.
    pub fn list(&self) -> Result<Vec<ScriptRecord>, StoreError> {
        // One pass over the folder for both kinds of file, so both report the same errors and
        // both see the same entries. Sorted by name: which of two `.osts` files with the same
        // slug wins must not depend on the order the file system returns them in.
        let mut paths = self.entry_names()?;
        paths.sort();
        let mut out = Vec::new();
        for path in &paths {
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            if !valid_id(id) {
                log::warn!("ignoring script file with an invalid id: {}", self.root.join(path).display());
                continue;
            }
            match self.read_record(path) {
                // A copy such as `band-copy.json` holding `"id": "band"` would be listed twice and
                // could never be loaded or deleted by id: skip it, as an invalid id is skipped.
                Ok(record) if record.id != id => {
                    log::warn!("ignoring script file {}: its id is `{}`", self.root.join(path).display(), record.id);
                }
                Ok(record) => out.push(record),
                Err(e) => log::warn!("ignoring damaged script file {}: {e}", self.root.join(path).display()),
            }
        }
        // `.osts` files put in the folder by Excel (or a synced OneDrive folder) are scripts
        // too: they appear in the list and run from there, without an import step. A record with
        // the same name or id wins, so saving a script never shadows itself twice.
        let mut seen_names: Vec<String> = out.iter().map(|r| r.name.clone()).collect();
        let mut seen_ids: Vec<String> = out.iter().map(|r| r.id.clone()).collect();
        for path in &paths {
            if path.extension().and_then(|e| e.to_str()) != Some("osts") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            let id = slug(stem);
            if !valid_id(&id) || seen_ids.iter().any(|x| x == &id) {
                continue;
            }
            // `script.import` refuses files over the limit; the list must not read one either, and
            // the read itself is bounded: a synced folder can grow the file between any check and
            // the read, so one byte over the limit is read and then refused.
            let mut bytes = Vec::new();
            let limit = crate::osts::MAX_OSTS_BYTES as u64 + 1;
            let opened = match self.open_at(path) {
                Ok(file) => file,
                Err(e) => {
                    log::warn!("ignoring unreadable .osts file: {} ({e})", self.root.join(path).display());
                    continue;
                }
            };
            let modified = opened
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis().min(u128::from(u64::MAX)) as u64);
            let read = std::io::Read::read_to_end(&mut opened.take(limit), &mut bytes);
            if read.is_err() || bytes.len() > crate::osts::MAX_OSTS_BYTES {
                log::warn!("ignoring oversized or unreadable .osts file: {}", self.root.join(path).display());
                continue;
            }
            // The revision is a hash of the bytes that were read, so it always describes the body
            // the editor holds; a file changed after this read gets a different revision.
            let revision = {
                use std::hash::{Hash, Hasher};
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                bytes.hash(&mut hasher);
                hasher.finish()
            };
            let Ok(text) = String::from_utf8(bytes) else { continue };
            let Ok(file) = crate::osts::OstsFile::parse(&text) else { continue };
            let name = if file.description.trim().is_empty() { stem.to_string() } else { file.description.clone() };
            if seen_names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                continue;
            }
            seen_names.push(name.clone());
            seen_ids.push(id.clone());
            out.push(ScriptRecord {
                id,
                name,
                code: file.code(),
                created: modified,
                modified,
                revision,
                osts: Some(crate::osts::OstsMeta::from_file(&file)),
                osts_file: true,
            });
        }
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        Ok(out)
    }

    pub fn load(&self, id: &str) -> Result<ScriptRecord, StoreError> {
        let name = Self::name_for(id)?;
        if !self.exists_at(&name) {
            // A `.osts` file in the folder (from Excel) is a script too; its id is its slug.
            return self.list()?.into_iter().find(|r| r.id == id).ok_or_else(|| StoreError::NotFound(id.to_string()));
        }
        match self.read_record(&name) {
            // A record whose `id` is not its file name (a copy such as `band-copy.json`) is not
            // accepted: `list` skips it, so load the record `list` shows instead.
            Ok(record) if record.id == id => Ok(record),
            Ok(_) => self.list()?.into_iter().find(|r| r.id == id).ok_or_else(|| StoreError::NotFound(id.to_string())),
            // `list` skips a damaged record and may list the `.osts` file beside it; load the
            // record the list shows rather than the damage.
            Err(error) => match self.list()?.into_iter().find(|r| r.id == id) {
                Some(record) => Ok(record),
                None => Err(error),
            },
        }
    }

    /// Saves `code` under `name`: an existing script with that name (ignoring case) is replaced
    /// and keeps its id and creation time; otherwise a new id is made from the name.
    pub fn save(&self, name: &str, code: &str) -> Result<ScriptRecord, StoreError> {
        self.save_with(name, code, None, None, None)
    }

    /// Like [`save_imported`], with the create-only/selected-id guard of [`save_checked`].
    pub fn save_imported_checked(
        &self,
        name: &str,
        code: &str,
        meta: crate::osts::OstsMeta,
        expected_id: Option<&str>,
    ) -> Result<ScriptRecord, StoreError> {
        self.save_with(name, code, Some(meta), expected_id, None)
    }

    /// Saves with the record the caller had selected (`Some("")` for a new draft): the save fails
    /// when another window's script now owns that name or the selected record disappeared.
    pub fn save_checked(&self, name: &str, code: &str, expected_id: Option<&str>) -> Result<ScriptRecord, StoreError> {
        self.save_with(name, code, None, expected_id, None)
    }

    /// Like [`save_checked`], with the revision the editor loaded: a record changed since then is
    /// refused instead of overwritten.
    pub fn save_checked_revision(
        &self,
        name: &str,
        code: &str,
        expected_id: Option<&str>,
        expected_modified: u64,
    ) -> Result<ScriptRecord, StoreError> {
        self.save_with(name, code, None, expected_id, Some(expected_modified))
    }

    /// Saves a script imported from an `.osts` file, keeping its fields. Saving over the same
    /// name keeps the file's metadata unless this import has its own.
    pub fn save_imported(&self, name: &str, code: &str, meta: crate::osts::OstsMeta) -> Result<ScriptRecord, StoreError> {
        self.save_with(name, code, Some(meta), None, None)
    }

    fn save_with(
        &self,
        name: &str,
        code: &str,
        meta: Option<crate::osts::OstsMeta>,
        expected_id: Option<&str>,
        expected_modified: Option<u64>,
    ) -> Result<ScriptRecord, StoreError> {
        // Same-name saves from the desktop and the CLI target one folder: serialize the name
        // lookup and creation across processes so two saves cannot pick two ids for one name.
        #[cfg(not(target_arch = "wasm32"))]
        let _lock = {
            if matches!(self.folder, Folder::Path) {
                std::fs::create_dir_all(&self.root)?;
            }
            self.lock()?
        };
        let name = syntax::check_name(name).map_err(StoreError::Invalid)?;
        syntax::check(code)?;
        let mut records = self.list()?;
        let now = now_millis();
        let existing = records.iter().position(|r| r.name.eq_ignore_ascii_case(name));
        if let Some(expected) = expected_id {
            if expected.is_empty() {
                // A new draft must not replace another window's script of the same name.
                if existing.is_some() {
                    return Err(StoreError::Invalid(format!("a script called `{name}` already exists; choose another name")));
                }
            } else {
                // The selected record must still exist, independently of the destination name
                // (a rename to an unused name is allowed).
                let Some(loaded) = records.iter().find(|r| r.id == expected) else {
                    return Err(StoreError::Invalid("the selected script no longer exists; save it under a new name".into()));
                };
                if let Some(modified) = expected_modified
                    && loaded.revision_token() != modified
                {
                    return Err(StoreError::Invalid("the script changed in another window; reload it before saving".into()));
                }
                if let Some(i) = existing
                    && records[i].id != expected
                {
                    return Err(StoreError::Invalid(format!("`{name}` changed in another window; reload it before saving")));
                }
            }
        }
        let selected = expected_id.filter(|id| !id.is_empty()).and_then(|id| records.iter().position(|r| r.id == id));
        let brand_new = existing.is_none() && selected.is_none();
        let record = match (existing, selected) {
            (None, Some(i)) => {
                // The selected record is being renamed to an unused name: keep its id, creation
                // time and metadata instead of creating a second record. An interchange file is
                // still the person's own: a managed JSON record under its id would hide it.
                let record_osts = records[i].osts_file;
                if record_osts {
                    return Err(StoreError::Invalid(format!("`{name}` is an .osts file in the scripts folder; remove the file itself")));
                }
                let mut record = records.remove(i);
                record.name = name.to_string();
                record.code = code.to_string();
                record.modified = now.max(record.modified.saturating_add(1));
                record.revision = record.modified;
                if meta.is_some() {
                    record.osts = meta;
                }
                record
            }
            (Some(i), _) => {
                let mut record = records.remove(i);
                // The match is the `.osts` file in the folder, not a record of ours: a `.json`
                // record beside it would hide the file in `list`, and `delete` removes only the
                // record, so the file's old code would reappear as if the delete had failed.
                // As with `delete`, the file is the person's own: `script.import` copies it into
                // a record of its own instead. The record's source decides, not whether
                // `<id>.json` exists: a damaged record beside the file is still not ours.
                if record.osts_file {
                    return Err(StoreError::Invalid(format!("`{name}` is an .osts file in the scripts folder; remove the file itself")));
                }
                record.name = name.to_string();
                record.code = code.to_string();
                record.modified = now.max(record.modified.saturating_add(1));
                record.revision = record.modified;
                if meta.is_some() {
                    record.osts = meta.clone();
                }
                record
            }
            (None, None) => {
                if records.len() >= MAX_SCRIPTS {
                    return Err(StoreError::Invalid(format!("there can be at most {MAX_SCRIPTS} saved scripts")));
                }
                let mut record = ScriptRecord::new("", name, code, now);
                record.osts = meta;
                // A new record reserves its `<id>.json` with `create_new` before the rename. If
                // another process took that name first, pick the next suffix instead of replacing
                // its record.
                let mut skipped: Vec<String> = Vec::new();
                loop {
                    record.id = self.unique_id(name, &records, &skipped);
                    match self.write(&record, true) {
                        Ok(()) => break record,
                        Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists && skipped.len() < 32 => {
                            skipped.push(record.id.clone());
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
        };
        if !brand_new {
            self.write(&record, false)?;
        }
        Ok(record)
    }

    pub fn delete(&self, id: &str) -> Result<(), StoreError> {
        let name = Self::name_for(id)?;
        // A save holds this same lock while it resolves identity and publishes; a delete that did
        // not take it could remove the record between Save's check and write, undoing the delete.
        // If the store folder is absent there is nothing to delete, and continuing without the
        // lock could reach a record a concurrent creator just wrote.
        #[cfg(not(target_arch = "wasm32"))]
        let _lock = match self.lock() {
            Ok(lock) => Some(lock),
            Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Err(StoreError::NotFound(id.to_string())),
            Err(e) => return Err(e),
        };
        // `list`/`load` select the `.osts` record when it shadows a rejected JSON file; removing
        // that rejected JSON would report success while the listed script remains.
        if self.list()?.iter().any(|r| r.id == id && r.osts_file) {
            return Err(StoreError::Invalid(format!("`{id}` is an .osts file in the scripts folder; remove the file itself")));
        }
        // An `.osts` file with this slug may be hidden by the JSON record `list` shows. Removing
        // the JSON would bring the file's old code back as if the delete had failed.
        if self.osts_with_id(id)? {
            return Err(StoreError::Invalid(format!("`{id}` is also an .osts file in the scripts folder; remove the file itself")));
        }
        match self.remove_at(&name) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // An `.osts` file in the folder is listed as a script, but it is the person's own
                // file (or a synced one): say so instead of "there is no script with id …".
                if self.list()?.iter().any(|r| r.id == id && r.osts_file) {
                    Err(StoreError::Invalid(format!("`{id}` is an .osts file in the scripts folder; remove the file itself")))
                } else {
                    Err(StoreError::NotFound(id.to_string()))
                }
            }
            Err(e) => Err(StoreError::Io(e)),
        }
    }

    /// Whether `list` would accept an `.osts` file in the folder under this record id. A malformed
    /// file is skipped by `list`, so it cannot resurface and must not block a delete.
    fn osts_with_id(&self, id: &str) -> Result<bool, StoreError> {
        for path in self.entry_names()? {
            if path.extension().and_then(|e| e.to_str()) != Some("osts") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            if slug(stem) != id {
                continue;
            }
            let mut bytes = Vec::new();
            let limit = crate::osts::MAX_OSTS_BYTES as u64 + 1;
            let read = self.open_at(&path).and_then(|file| std::io::Read::read_to_end(&mut file.take(limit), &mut bytes));
            if read.is_err() || bytes.len() > crate::osts::MAX_OSTS_BYTES {
                continue;
            }
            let Ok(text) = String::from_utf8(bytes) else { continue };
            if crate::osts::OstsFile::parse(&text).is_ok() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// A name not in use: `base`, then `base 2`, `base 3`…
    pub fn free_name(&self, base: &str) -> Result<String, StoreError> {
        let records = self.list()?;
        let base = syntax::check_name(base).map_err(StoreError::Invalid)?.to_string();
        if !records.iter().any(|r| r.name.eq_ignore_ascii_case(&base)) {
            return Ok(base);
        }
        for n in 2..=MAX_SCRIPTS.saturating_add(1) {
            let suffix = format!(" {n}");
            // Leave room for the suffix inside the name limit: a full-length base trimmed only by
            // `check_name` would otherwise produce a candidate every save rejects.
            let room = crate::MAX_NAME_CHARS.saturating_sub(suffix.chars().count());
            let stem: String = base.chars().take(room).collect();
            let stem = stem.trim_end();
            if stem.is_empty() {
                break;
            }
            let candidate = format!("{stem}{suffix}");
            if syntax::check_name(&candidate).is_err() {
                continue;
            }
            if !records.iter().any(|r| r.name.eq_ignore_ascii_case(&candidate)) {
                return Ok(candidate);
            }
        }
        Err(StoreError::Invalid("there are too many scripts with that name".into()))
    }

    fn unique_id(&self, name: &str, records: &[ScriptRecord], skipped: &[String]) -> String {
        let taken =
            |id: &str| records.iter().any(|r| r.id == id) || skipped.iter().any(|s| s == id) || self.exists_at(&PathBuf::from(format!("{id}.json")));
        let base = slug(name);
        if !taken(&base) {
            return base;
        }
        for n in 2..=MAX_SCRIPTS.saturating_add(1) {
            let candidate = format!("{base}-{n}");
            if candidate.len() <= MAX_ID_LEN && !taken(&candidate) {
                return candidate;
            }
        }
        let fallback = format!("script-{}", now_millis());
        if fallback.len() <= MAX_ID_LEN && !taken(&fallback) {
            return fallback;
        }
        // Ids are short and the store is capped; two of this shape can only collide after a
        // pathological number of saves in one millisecond.
        format!("script-{}", now_millis().wrapping_add(records.len() as u64))
    }

    fn write(&self, record: &ScriptRecord, reserve: bool) -> Result<(), StoreError> {
        let name = Self::name_for(&record.id)?;
        let bytes = serde_json::to_vec_pretty(record).map_err(|e| StoreError::Damaged(e.to_string()))?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(StoreError::Invalid(format!("the script record would be {} bytes; at most {MAX_RECORD_BYTES} are kept", bytes.len())));
        }
        // Never publish a record the reader would reject: serde_json's depth limit applies on
        // read, so a deep `osts.extra` value must fail here rather than hide the saved script.
        serde_json::from_slice::<ScriptRecord>(&bytes).map_err(|e| StoreError::Damaged(format!("the script record would not read back: {e}")))?;
        match &self.folder {
            #[cfg(not(target_arch = "wasm32"))]
            Folder::Pinned(dir) => return Self::write_pinned(dir, &name, &bytes, reserve),
            #[cfg(not(target_arch = "wasm32"))]
            Folder::Absent => return Err(StoreError::NoFolder),
            Folder::Path => {}
        }
        std::fs::create_dir_all(&self.root)?;
        let path = self.root.join(&name);
        // A new record reserves its final name before the rename, so a concurrent save that picked
        // the same id cannot be replaced silently.
        if reserve {
            std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
        }
        let cleanup = |temp: &Path| {
            let _ = std::fs::remove_file(temp);
            if reserve {
                let _ = std::fs::remove_file(&path);
            }
        };
        // A temporary file of our own, created exclusively and unique per save: a desktop save and
        // a CLI save of the same script can never rename each other's content.
        let (temp, mut file) = match self.temp_file(&path) {
            Ok(v) => v,
            Err(e) => {
                if reserve {
                    let _ = std::fs::remove_file(&path);
                }
                return Err(e);
            }
        };
        let written = std::io::Write::write_all(&mut file, &bytes).and_then(|()| std::io::Write::flush(&mut file));
        drop(file);
        if let Err(e) = written {
            cleanup(&temp);
            return Err(StoreError::Io(e));
        }
        // `fs::rename` replaces the target on every platform (`MOVEFILE_REPLACE_EXISTING` on
        // Windows), so a failed rename leaves the saved script untouched.
        if let Err(e) = std::fs::rename(&temp, &path) {
            cleanup(&temp);
            return Err(StoreError::Io(e));
        }
        Ok(())
    }

    /// A sibling temporary file for one save, created exclusively.
    fn temp_file(&self, path: &Path) -> Result<(PathBuf, std::fs::File), StoreError> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("script");
        for _ in 0..8 {
            let name = format!("{stem}.{}.{}.json.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
            let temp = path.with_file_name(name);
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&temp) {
                Ok(file) => return Ok((temp, file)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(StoreError::Io(e)),
            }
        }
        Err(StoreError::Io(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "could not make a temporary file beside the script")))
    }

    /// Saves through a pinned scripts folder handle: temporary-file creation and rename are both
    /// relative to that handle, never the checked pathname.
    #[cfg(not(target_arch = "wasm32"))]
    fn write_pinned(dir: &cap_std::fs::Dir, name: &Path, bytes: &[u8], reserve: bool) -> Result<(), StoreError> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let stem = name.file_stem().and_then(|s| s.to_str()).unwrap_or("script");
        if reserve {
            let mut reserve_options = cap_std::fs::OpenOptions::new();
            reserve_options.write(true).create_new(true);
            dir.open_with(name, &reserve_options)?;
        }
        let cleanup = |temp: &str| {
            let _ = dir.remove_file(temp);
            if reserve {
                let _ = dir.remove_file(name);
            }
        };
        for _ in 0..8 {
            let temp = format!("{stem}.{}.{}.json.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
            let mut options = cap_std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            match dir.open_with(&temp, &options) {
                Ok(mut file) => {
                    let written = std::io::Write::write_all(&mut file, bytes).and_then(|()| std::io::Write::flush(&mut file));
                    drop(file);
                    if let Err(e) = written {
                        cleanup(&temp);
                        return Err(StoreError::Io(e));
                    }
                    if let Err(e) = dir.rename(&temp, dir, name) {
                        cleanup(&temp);
                        return Err(StoreError::Io(e));
                    }
                    return Ok(());
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    if reserve {
                        let _ = dir.remove_file(name);
                    }
                    return Err(StoreError::Io(e));
                }
            }
        }
        if reserve {
            let _ = dir.remove_file(name);
        }
        Err(StoreError::Io(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "could not make a temporary file beside the script")))
    }

    fn read_record(&self, name: &Path) -> Result<ScriptRecord, StoreError> {
        let mut bytes = Vec::new();
        let limit = MAX_RECORD_BYTES as u64 + 1;
        self.open_at(name).and_then(|file| std::io::Read::read_to_end(&mut file.take(limit), &mut bytes))?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(StoreError::Damaged(format!("{} is larger than {MAX_RECORD_BYTES} bytes", self.root.join(name).display())));
        }
        let record: ScriptRecord = serde_json::from_slice(&bytes).map_err(|e| StoreError::Damaged(e.to_string()))?;
        if !valid_id(&record.id) {
            return Err(StoreError::Damaged(format!("`{}` is not a script id", record.id)));
        }
        Ok(record)
    }
}

/// Opens a script file for reading without letting the folder block us: on Unix the open is
/// nonblocking and does not follow a symlink, and only a regular file is returned. A named pipe (a
/// FIFO with no writer, or one swapped in after the directory scan) would otherwise block
/// `script.list` — and with it the pane — forever.
pub fn open_regular(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW).open(path)?
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: read the entry itself, never a link placed at its name.
        std::fs::OpenOptions::new().read(true).custom_flags(0x0020_0000).open(path)?
    };
    #[cfg(all(not(unix), not(windows)))]
    let file = std::fs::File::open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(file)
}

/// The largest record the store writes and reads: the code (bounded at 100,000 characters) plus an
/// imported `.osts`'s metadata, which is itself bounded at `MAX_OSTS_BYTES` but can grow when it is
/// pretty-printed. A record over this is refused on save, so `list`/`load` never skip one the
/// store wrote.
const MAX_RECORD_BYTES: usize = 2 * crate::osts::MAX_OSTS_BYTES;

/// Holds the OS advisory lock on the scripts folder's save lock file.
#[cfg(not(target_arch = "wasm32"))]
struct StoreLock {
    _file: std::fs::File,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = self._file.unlock();
    }
}

/// Opens a script file through a pinned scripts folder handle: on Unix nonblocking and without
/// following a final symlink, and only a regular file is returned.
#[cfg(not(target_arch = "wasm32"))]
fn open_regular_in(dir: &cap_std::fs::Dir, name: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    let file = {
        use cap_std::fs::OpenOptionsExt;
        let mut options = cap_std::fs::OpenOptions::new();
        options.read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)._cap_fs_ext_follow(cap_primitives::fs::FollowSymlinks::No);
        dir.open_with(name, &options)?.into_std()
    };
    #[cfg(windows)]
    let file = {
        use cap_std::fs::OpenOptionsExt;
        let mut options = cap_std::fs::OpenOptions::new();
        options.read(true).custom_flags(0x0020_0000);
        dir.open_with(name, &options)?.into_std()
    };
    #[cfg(all(not(unix), not(windows)))]
    let file = dir.open(name)?.into_std();
    if !file.metadata()?.file_type().is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(file)
}

/// An id is `[a-z0-9-]`, starts and ends with a letter or digit, and is at most
/// [`MAX_ID_LEN`] bytes. This is what keeps `../` and absolute paths out of the store.
pub fn valid_id(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_ID_LEN {
        return false;
    }
    let bytes = id.as_bytes();
    let edge = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    edge(bytes[0]) && edge(bytes[bytes.len() - 1]) && bytes.iter().all(|b| edge(*b) || *b == b'-')
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
        if out.len() >= 40 {
            break;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() { "script".into() } else { trimmed.to_string() }
}

// web_time is std's clock on native and the JavaScript clock on wasm, so this call is safe
// everywhere; the lint that guards std's trapping wasm implementation does not apply.
#[allow(clippy::disallowed_methods)]
fn now_millis() -> u64 {
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(tag: &str) -> ScriptStore {
        let root = std::env::temp_dir().join(format!("gridcraft-script-{}-{tag}-{}", std::process::id(), now_millis()));
        let _ = std::fs::remove_dir_all(&root);
        ScriptStore::new(root)
    }

    fn code(value: &str) -> String {
        format!("function main(workbook: ExcelScript.Workbook) {{\n  workbook.getActiveWorksheet().getRange(\"A1\").setValue({value});\n}}")
    }

    #[test]
    fn saves_lists_loads_and_deletes() {
        let s = store("basic");
        let a = s.save("Band", &code("1")).unwrap();
        assert_eq!(a.id, "band");
        assert_eq!(s.list().unwrap().len(), 1);
        assert_eq!(s.load("band").unwrap().code, code("1"));
        let b = s.save("Band", &code("2")).unwrap();
        assert_eq!(b.id, a.id);
        assert_eq!(b.created, a.created);
        assert!(b.modified >= a.modified);
        assert_eq!(s.load("band").unwrap().code, code("2"));
        assert_eq!(s.list().unwrap().len(), 1);
        // A save leaves no temporary file behind.
        let temps: Vec<String> = std::fs::read_dir(s.root())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(temps.is_empty(), "{temps:?}");
        s.delete(&b.id).unwrap();
        assert!(s.list().unwrap().is_empty());
        assert!(matches!(s.load("band"), Err(StoreError::NotFound(_))));
    }

    #[test]
    fn renaming_an_osts_record_is_refused() {
        let s = store("rename-osts");
        std::fs::create_dir_all(s.root()).unwrap();
        std::fs::write(s.root().join("Excel Script.osts"), osts_text("From Excel")).unwrap();
        let id = s.list().unwrap()[0].id.clone();
        let error = s.save_checked("Other", &code("1"), Some(&id)).unwrap_err().to_string();
        assert!(error.contains("remove the file itself"), "{error}");
        assert!(s.root().join("Excel Script.osts").exists());
    }

    #[test]
    fn save_checked_requires_the_selected_record() {
        let s = store("save-checked");
        let a = s.save_checked("Band", &code("1"), Some("")).unwrap();
        assert_eq!(a.id, "band");
        let error = s.save_checked("Band", &code("2"), Some("")).unwrap_err().to_string();
        assert!(error.contains("already exists"), "{error}");
        let error = s.save_checked("Band", &code("2"), Some("missing")).unwrap_err().to_string();
        assert!(error.contains("no longer exists"), "{error}");
        let other = s.save("Other", &code("9")).unwrap();
        let error = s.save_checked("Other", &code("2"), Some(&a.id)).unwrap_err().to_string();
        assert!(error.contains("changed"), "{error}");
        s.save_checked("Band", &code("2"), Some(&a.id)).unwrap();
        assert!(s.list().unwrap().iter().any(|r| r.id == a.id && r.code.contains("setValue(2)")));
        // Renaming the selected record to an unused name keeps its id instead of copying it.
        // A revision precondition refuses an editor whose loaded copy moved on.
        let current = s.load(&a.id).unwrap();
        let error = s.save_checked_revision("Third", &code("4"), Some(&a.id), current.modified + 1).unwrap_err().to_string();
        assert!(error.contains("changed in another window"), "{error}");
        s.save_checked_revision("Third", &code("3"), Some(&a.id), current.modified).unwrap();
        let renamed = s.save_checked("Third", &code("3"), Some(&a.id)).unwrap();
        assert_eq!(renamed.name, "Third");
        assert_eq!(renamed.id, a.id);
        assert_eq!(s.list().unwrap().len(), 2);
        assert!(s.list().unwrap().iter().any(|r| r.id == other.id));
    }

    #[test]
    fn names_that_share_a_slug_get_distinct_ids() {
        let s = store("slug");
        let a = s.save("Band 1", &code("1")).unwrap();
        let b = s.save("Band-1", &code("2")).unwrap();
        let c = s.save("band 1", &code("3")).unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(c.id, a.id, "a name that differs only in case replaces the script");
    }

    #[test]
    fn rejects_path_traversal_ids() {
        let s = store("traversal");
        for id in ["../x", "..", "a/b", "a\\b", "A", "", "-a", "a-", "a.b", &"a".repeat(MAX_ID_LEN + 1)] {
            assert!(!valid_id(id), "{id:?}");
            assert!(matches!(s.load(id), Err(StoreError::InvalidId(_))), "{id:?}");
            assert!(matches!(s.delete(id), Err(StoreError::InvalidId(_))), "{id:?}");
        }
        assert!(valid_id("a"));
        assert!(valid_id("a-1"));
        assert!(valid_id("2"));
    }

    #[test]
    fn delete_on_a_missing_store_is_not_found() {
        let s = store("delete-missing");
        assert!(matches!(s.delete("band"), Err(StoreError::NotFound(_))));
    }

    #[test]
    fn delete_refuses_when_an_osts_file_would_resurface() {
        let s = store("osts-delete-json");
        std::fs::create_dir_all(s.root()).unwrap();
        s.save("Band", &code("1")).unwrap();
        std::fs::write(s.root().join("band.osts"), osts_text("Band")).unwrap();
        let error = s.delete("band").unwrap_err().to_string();
        assert!(error.contains("remove the file itself"), "{error}");
        assert!(s.root().join("band.json").exists(), "the JSON record was not removed");
        // A malformed `.osts` file is skipped by `list`; it cannot resurface and does not block.
        std::fs::write(s.root().join("band.osts"), b"{ not json").unwrap();
        s.delete("band").unwrap();
        assert!(!s.root().join("band.json").exists());
    }

    #[test]
    fn delete_says_what_a_listed_osts_script_is_beside_a_damaged_json() {
        let s = store("osts-delete-damaged");
        std::fs::create_dir_all(s.root()).unwrap();
        std::fs::write(s.root().join("Excel Script.osts"), osts_text("From Excel")).unwrap();
        std::fs::write(s.root().join("excel-script.json"), b"{ not json").unwrap();
        assert_eq!(s.list().unwrap().len(), 1);
        let error = s.delete("excel-script").unwrap_err().to_string();
        assert!(error.contains("remove the file itself"), "{error}");
        assert!(s.root().join("excel-script.json").exists(), "the rejected JSON was not removed");
    }

    #[test]
    fn a_damaged_file_does_not_hide_the_others() {
        let s = store("damaged");
        s.save("Good", &code("1")).unwrap();
        std::fs::write(s.root().join("bad.json"), b"{ not json").unwrap();
        std::fs::write(s.root().join("..json"), b"{}").unwrap();
        let list = s.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Good");
    }

    #[test]
    fn refuses_invalid_names_and_syntax() {
        let s = store("invalid");
        assert!(matches!(s.save("", &code("1")), Err(StoreError::Invalid(_))));
        assert!(matches!(s.save("X", "{"), Err(StoreError::Syntax(_))));
        assert!(matches!(s.save("X", ""), Err(StoreError::Syntax(_))));
    }

    #[test]
    fn free_name_counts_up() {
        let s = store("free");
        assert_eq!(s.free_name("Recorded Script").unwrap(), "Recorded Script");
        s.save("Recorded Script", &code("1")).unwrap();
        assert_eq!(s.free_name("Recorded Script").unwrap(), "Recorded Script 2");
        s.save("recorded script 2", &code("2")).unwrap();
        assert_eq!(s.free_name("Recorded Script").unwrap(), "Recorded Script 3");
        // A full-length name leaves room for the suffix instead of returning a name save rejects.
        let long = "x".repeat(crate::MAX_NAME_CHARS);
        s.save(&long, &code("3")).unwrap();
        let next = s.free_name(&long).unwrap();
        assert!(next.chars().count() <= crate::MAX_NAME_CHARS, "{next}");
        s.save(&next, &code("4")).unwrap();
    }

    #[test]
    fn concurrent_saves_of_one_name_keep_one_record() {
        let s = store("concurrent");
        let a = s.clone();
        let b = s.clone();
        let (first, second) = std::thread::scope(|scope| {
            let a = scope.spawn(move || a.save("Band", &code("1")));
            let b = scope.spawn(move || b.save("band", &code("2")));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert!(first.is_ok(), "{first:?}");
        assert!(second.is_ok(), "{second:?}");
        let listed = s.list().unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert!(listed[0].name.eq_ignore_ascii_case("band"));
    }

    #[test]
    fn a_held_save_lock_times_out_instead_of_hanging() {
        let s = store("lock-timeout");
        std::fs::create_dir_all(s.root()).unwrap();
        let _held = s.lock().unwrap();
        let error = s.save("Band", &code("1")).unwrap_err().to_string();
        assert!(error.contains("still in progress"), "{error}");
        assert!(s.root().join(".gridcraft-scripts.lock").exists(), "the lock file is never deleted");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_save_lock_is_refused() {
        let s = store("symlink-lock");
        std::fs::create_dir_all(s.root()).unwrap();
        let outside = std::env::temp_dir().join(format!("gridcraft-lock-target-{}", std::process::id()));
        let _ = std::fs::remove_file(&outside);
        std::os::unix::fs::symlink(&outside, s.root().join(".gridcraft-scripts.lock")).unwrap();
        let error = s.save("Band", &code("1")).unwrap_err().to_string();
        assert!(error.contains("symlink"), "{error}");
        assert!(!outside.exists(), "the lock target was not created");
    }

    #[test]
    fn a_persistent_lock_file_does_not_block_a_save() {
        let s = store("persistent-lock");
        std::fs::create_dir_all(s.root()).unwrap();
        let lock = s.root().join(".gridcraft-scripts.lock");
        std::fs::write(&lock, b"").unwrap();
        s.save("Band", &code("1")).unwrap();
        assert!(lock.exists(), "the advisory lock file persists and is reused");
    }

    #[test]
    fn a_new_save_does_not_reuse_an_unlisted_id_file() {
        let s = store("reserve");
        s.save("Band", &code("1")).unwrap();
        // A copy `list` skips still owns its file name: a new save must not rename over it.
        std::fs::copy(s.root().join("band.json"), s.root().join("band-2.json")).unwrap();
        let saved = s.save("Band!", &code("2")).unwrap();
        assert_ne!(saved.id, "band-2");
        assert!(std::fs::read_to_string(s.root().join("band-2.json")).unwrap_or_default().contains("setValue(1)"));
    }

    #[test]
    fn an_osts_file_in_the_folder_is_a_script() {
        let s = store("osts");
        std::fs::create_dir_all(s.root()).unwrap();
        let text = serde_json::json!({
            "version": "0.3.0",
            "body": "function main(workbook: ExcelScript.Workbook) {\r\n}\r\n",
            "description": "From Excel",
            "noCodeMetadata": "",
            "parameterInfo": "{\"version\":1}",
            "apiInfo": "{\"variant\":\"synchronous\"}"
        })
        .to_string();
        std::fs::write(s.root().join("Excel Script.osts"), text).unwrap();
        let list = s.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "From Excel");
        assert_eq!(list[0].id, "excel-script");
        assert!(list[0].code.contains("function main"));
        assert!(s.load("excel-script").is_ok());
        // Saving over it would write a `.json` record that hides the file in `list`, and a later
        // delete would remove only the record, bringing the file's old code back: the file
        // itself is the person's, as `delete` says — `script.import` copies it into a record.
        assert!(matches!(s.save("From Excel", &code("1")), Err(StoreError::Invalid(_))));
        assert_eq!(s.list().unwrap().len(), 1);
    }

    fn osts_text(description: &str) -> String {
        serde_json::json!({
            "version": "0.3.0",
            "body": "function main(workbook: ExcelScript.Workbook) {\r\n}\r\n",
            "description": description,
            "noCodeMetadata": "",
            "parameterInfo": "{\"version\":1}",
            "apiInfo": "{\"variant\":\"synchronous\"}"
        })
        .to_string()
    }

    #[test]
    fn an_osts_script_is_listed_but_delete_says_what_it_is() {
        let s = store("osts-delete");
        std::fs::create_dir_all(s.root()).unwrap();
        std::fs::write(s.root().join("Excel Script.osts"), osts_text("From Excel")).unwrap();
        assert_eq!(s.list().unwrap().len(), 1);
        // The pane's Delete passes the listed id; the person's file is not removed silently.
        let error = s.delete("excel-script").unwrap_err().to_string();
        assert!(error.contains(".osts") && error.contains("excel-script"), "{error}");
        assert!(matches!(s.delete("no-such-script"), Err(StoreError::NotFound(_))));
    }

    #[test]
    fn a_damaged_record_beside_an_osts_file_does_not_make_it_savable() {
        // `list` reads `Excel Script` from the `.osts` file; a damaged `excel-script.json` beside
        // it is not a record of ours, so a save must still say the file is the person's rather
        // than overwrite the file's code through a new record.
        let s = store("osts-damaged");
        std::fs::create_dir_all(s.root()).unwrap();
        std::fs::write(s.root().join("Excel Script.osts"), osts_text("From Excel")).unwrap();
        std::fs::write(s.root().join("excel-script.json"), b"{ not json").unwrap();
        let list = s.list().unwrap();
        assert_eq!(list.len(), 1, "the damaged record is left out, the file is listed");
        let error = s.save("From Excel", &code("1")).unwrap_err().to_string();
        assert!(error.contains("remove the file itself"), "{error}");
        assert!(!std::fs::read_to_string(s.root().join("excel-script.json")).unwrap_or_default().contains("setValue"));
    }

    #[test]
    fn load_ignores_a_record_whose_id_is_not_its_file_name() {
        // `list` skips `excel-script.json` when its record carries another id; `load` must apply
        // the same rule and return the `.osts` script `list` shows, never the mismatched record.
        let s = store("load-id-mismatch");
        std::fs::create_dir_all(s.root()).unwrap();
        std::fs::write(s.root().join("Excel Script.osts"), osts_text("From Excel")).unwrap();
        let foreign = ScriptRecord::new("other", "Other", code("9"), now_millis());
        std::fs::write(s.root().join("excel-script.json"), serde_json::to_vec(&foreign).unwrap()).unwrap();
        let listed = s.list().unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0].id, "excel-script");
        let loaded = s.load("excel-script").unwrap();
        assert_eq!(loaded.name, "From Excel");
        assert!(loaded.code.contains("function main"), "{}", loaded.code);
        // Without the `.osts` file the mismatched record is not listed either: load is NotFound.
        std::fs::remove_file(s.root().join("Excel Script.osts")).unwrap();
        assert!(matches!(s.load("excel-script"), Err(StoreError::NotFound(_))));
    }

    #[test]
    fn load_falls_back_to_the_osts_record_beside_a_damaged_json() {
        // `list` shows the `.osts` file when the JSON record beside it is damaged; `load` must
        // resolve that same record so `script.run` and `script.export` work for a listed script.
        let s = store("load-osts-damaged");
        std::fs::create_dir_all(s.root()).unwrap();
        std::fs::write(s.root().join("Excel Script.osts"), osts_text("From Excel")).unwrap();
        std::fs::write(s.root().join("excel-script.json"), b"{ not json").unwrap();
        let record = s.load("excel-script").unwrap();
        assert_eq!(record.name, "From Excel");
        assert!(record.code.contains("function main"), "{}", record.code);
        // Without an `.osts` file the damaged record is still the error the caller must see.
        std::fs::remove_file(s.root().join("Excel Script.osts")).unwrap();
        assert!(matches!(s.load("excel-script"), Err(StoreError::Damaged(_))));
    }

    #[test]
    fn a_record_from_json_is_updated_beside_an_osts_file_with_its_slug() {
        // The listed record comes from our `.json` file, so it is ours to update even though an
        // `.osts` file with the same slug sits beside it (and `list` hides it behind the record).
        let s = store("json-beside-osts");
        std::fs::create_dir_all(s.root()).unwrap();
        s.save("Band", &code("1")).unwrap();
        std::fs::write(s.root().join("band.osts"), osts_text("Band")).unwrap();
        let saved = s.save("Band", &code("2")).unwrap();
        assert_eq!(saved.id, "band");
        assert!(s.load("band").unwrap().code.contains("setValue(2)"), "the record of ours is the one updated");
        assert!(std::fs::read_to_string(s.root().join("band.osts")).unwrap_or_default().contains("function main"));
    }

    #[test]
    fn saving_over_an_osts_script_leaves_no_json_shadow() {
        let s = store("osts-save");
        std::fs::create_dir_all(s.root()).unwrap();
        std::fs::write(s.root().join("Excel Script.osts"), osts_text("From Excel")).unwrap();
        let before = s.list().unwrap();
        assert_eq!(before.len(), 1);
        // The save that used to write a shadow beside the file is refused, as `delete` is.
        let error = s.save("From Excel", &code("2")).unwrap_err().to_string();
        assert!(error.contains(".osts"), "{error}");
        // No `.json` record appeared, so nothing can hide the file or resurrect its old code.
        assert!(!s.root().join("excel-script.json").exists());
        let after = s.list().unwrap();
        assert_eq!(after.len(), 1, "{after:?}");
        assert_eq!(after[0].id, before[0].id);
        assert_eq!(after[0].code, before[0].code);
        assert!(matches!(s.delete(&after[0].id), Err(StoreError::Invalid(_))));
    }

    #[test]
    fn a_record_the_reader_would_reject_is_refused_on_save() {
        let s = store("read-back");
        let mut extra = serde_json::Map::new();
        let mut value = serde_json::json!(1);
        // The record object, the `osts` object, `extra` and these arrays exceed serde_json's
        // default depth limit of 128 on read.
        for _ in 0..126 {
            value = serde_json::json!([value]);
        }
        extra.insert("payload".into(), value);
        let meta = crate::osts::OstsMeta { extra, ..Default::default() };
        let error = s.save_imported("Deep", &code("1"), meta).unwrap_err().to_string();
        assert!(error.contains("read back"), "{error}");
        assert!(s.list().unwrap().is_empty());
    }

    #[test]
    fn a_record_over_the_limit_is_refused_on_save() {
        let s = store("record-refused");
        let mut record = ScriptRecord::new("big", "Big", code("1"), now_millis());
        record.code = "x".repeat(2 * crate::osts::MAX_OSTS_BYTES + 1);
        assert!(matches!(s.write(&record, true), Err(StoreError::Invalid(_))), "the store refuses what list would skip");
    }

    #[test]
    fn a_record_whose_id_is_not_its_file_name_is_skipped() {
        let s = store("copy");
        let a = s.save("Band", &code("1")).unwrap();
        // A synced folder can leave a copy: its id no longer matches its file name, so it could
        // never be loaded or deleted by id.
        std::fs::copy(s.root().join(format!("{}.json", a.id)), s.root().join("band-copy.json")).unwrap();
        let list = s.list().unwrap();
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0].id, a.id);
    }

    #[test]
    fn an_oversized_record_is_skipped() {
        let s = store("record-huge");
        std::fs::create_dir_all(s.root()).unwrap();
        s.save("Good", &code("1")).unwrap();
        std::fs::write(s.root().join("huge.json"), " ".repeat(2 * crate::osts::MAX_OSTS_BYTES + 1)).unwrap();
        let list = s.list().unwrap();
        assert_eq!(list.len(), 1, "the huge record is skipped, not read");
        assert_eq!(list[0].name, "Good");
    }

    #[test]
    fn an_oversized_osts_file_is_never_read() {
        let s = store("osts-huge");
        std::fs::create_dir_all(s.root()).unwrap();
        // A valid `.osts` padded to exactly the limit is still read; one byte over is skipped.
        let mut at_limit = osts_text("Fits");
        at_limit.push_str(&" ".repeat(crate::osts::MAX_OSTS_BYTES - at_limit.len()));
        assert_eq!(at_limit.len(), crate::osts::MAX_OSTS_BYTES);
        std::fs::write(s.root().join("Fits.osts"), &at_limit).unwrap();
        let listed = s.list().unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0].id, "fits");
        let mut over = at_limit;
        over.push(' ');
        std::fs::write(s.root().join("Over.osts"), over).unwrap();
        let listed = s.list().unwrap();
        assert_eq!(listed.len(), 1, "a file one byte over the limit is skipped, not read: {listed:?}");
        assert_eq!(listed[0].id, "fits");
    }

    #[test]
    fn osts_slug_collisions_are_resolved_by_path_order() {
        let s = store("osts-slug");
        std::fs::create_dir_all(s.root()).unwrap();
        let text = |description: &str| {
            serde_json::json!({
                "version": "0.3.0",
                "body": "function main(workbook: ExcelScript.Workbook) {\r\n}\r\n",
                "description": description,
                "noCodeMetadata": "",
                "parameterInfo": "{\"version\":1}",
                "apiInfo": "{\"variant\":\"synchronous\"}"
            })
            .to_string()
        };
        // Both names slug to `a-script`: the file whose path sorts first wins, so the answer
        // does not depend on the order the file system lists the folder in.
        let first = s.root().join("A Script.osts");
        let second = s.root().join("a-script.osts");
        std::fs::write(&first, text("First")).unwrap();
        std::fs::write(&second, text("Second")).unwrap();
        let expected = if first < second { "First" } else { "Second" };
        let list = s.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, expected);
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_in_the_folder_is_skipped_without_blocking() {
        let s = store("fifo");
        std::fs::create_dir_all(s.root()).unwrap();
        // Both record kinds are opened no-follow and nonblocking: a `.osts` FIFO and a valid-id
        // `.json` FIFO with no writer must be skipped instead of blocking `script.list`.
        let made = ["Pipe.osts", "pipe.json"]
            .iter()
            .all(|name| std::process::Command::new("mkfifo").arg(s.root().join(name)).status().map(|status| status.success()).unwrap_or(false));
        if !made {
            return;
        }
        assert!(s.list().unwrap().is_empty(), "a FIFO is not a script");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_osts_file_is_not_a_script_in_the_folder() {
        let s = store("osts-link");
        std::fs::create_dir_all(s.root()).unwrap();
        let outside = std::env::temp_dir().join(format!("gridcraft-outside-{}-{}.osts", std::process::id(), now_millis()));
        let text = serde_json::json!({
            "version": "0.3.0",
            "body": "function main(workbook: ExcelScript.Workbook) {\r\n}\r\n",
            "description": "Outside",
            "noCodeMetadata": "",
            "parameterInfo": "{\"version\":1}",
            "apiInfo": "{\"variant\":\"synchronous\"}"
        })
        .to_string();
        std::fs::write(&outside, text).unwrap();
        std::os::unix::fs::symlink(&outside, s.root().join("Linked.osts")).unwrap();
        assert!(s.list().unwrap().is_empty(), "a link to a file outside the folder is not listed");
        let _ = std::fs::remove_file(&outside);
    }

    #[test]
    fn the_store_is_bounded() {
        let s = store("bounds");
        for n in 0..MAX_SCRIPTS {
            let record = ScriptRecord::new(format!("s{n}"), format!("S{n}"), code("1"), now_millis());
            s.write(&record, true).unwrap();
        }
        assert!(matches!(s.save("One more", &code("1")), Err(StoreError::Invalid(_))));
    }
}
