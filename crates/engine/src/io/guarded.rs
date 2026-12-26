//! A render may take arbitrarily long. Bind the decision to the directory
//! entry, not just its parent, and never blindly rename over a late arrival.
use super::FileIdentity;
use cap_std::fs::Dir;
use std::{ffi::OsStr, io};

#[cfg(windows)]
pub(super) fn identity(dir: &Dir, name: &OsStr) -> io::Result<FileIdentity> {
    use cap_std::fs::{OpenOptions, OpenOptionsExt};
    // Query file information without requesting data read or write access.
    let file = dir.open_with(name, OpenOptions::new().access_mode(0))?;
    same_file::Handle::from_file(file.into_std())
}

pub(super) fn entry(dir: &Dir, name: &OsStr) -> io::Result<Option<FileIdentity>> {
    let meta = match dir.symlink_metadata(name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt;
        Ok(Some((meta.dev(), meta.ino())))
    }
    #[cfg(windows)]
    {
        if !meta.is_file() {
            return Err(io::Error::other("Choose a regular output file"));
        }
        identity(dir, name).map(Some)
    }
}

pub(super) fn publish(
    dir: &Dir,
    name: &OsStr,
    expected: Option<FileIdentity>,
    bytes: &[u8],
    meta: io::Result<cap_std::fs::Metadata>,
) -> io::Result<same_file::Handle> {
    if entry(dir, name)? != expected || expected.is_some() != meta.is_ok() {
        return Err(io::Error::other("The destination changed during rendering"));
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    let folder = format!(".gridcraft-{:032x}.stage", u128::from_le_bytes(random));
    #[cfg(unix)]
    dir.create_dir_with(&folder, cap_std::fs::DirBuilderExt::mode(&mut cap_std::fs::DirBuilder::new(), 0o700))?;
    #[cfg(windows)]
    dir.create_dir(&folder)?;
    let result = (|| {
        let stage = dir.open_dir(&folder)?;
        let output = super::atomic_write(&stage, OsStr::new("output"), bytes, meta)?;
        let result = if let Some(old) = expected { replace(dir, name, &stage, &old, &output, &folder) } else { stage.hard_link("output", dir, name) };
        // A rollback can leave a third party's entry here. Never clean
        // up a displaced file as if it were our unpublished output.
        if result.is_ok() || owns(&stage, OsStr::new("output"), &output) {
            let _ = stage.remove_file("output");
        }
        result.map(|()| output)
    })();
    let _ = dir.remove_dir(&folder);
    #[cfg(unix)]
    if let Ok(parent) = dir.open(".") {
        let _ = parent.sync_all();
    }
    result
}

fn owns(dir: &Dir, name: &OsStr, file: &same_file::Handle) -> bool {
    entry(dir, name).is_ok_and(|id| super::matches_file(file, id.as_ref()))
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
fn replace(dir: &Dir, name: &OsStr, stage: &Dir, old: &FileIdentity, output: &same_file::Handle, folder: &str) -> io::Result<()> {
    use rustix::fs::{RenameFlags, renameat_with};
    let exchange = || renameat_with(stage, "output", dir, name, RenameFlags::EXCHANGE).map_err(io::Error::from);
    exchange()?;
    if entry(stage, OsStr::new("output")).is_ok_and(|id| id.as_ref() == Some(old)) {
        return Ok(());
    }
    if owns(dir, name, output) && exchange().is_ok() && owns(stage, OsStr::new("output"), output) {
        return Err(io::Error::other("The destination changed during publication"));
    }
    Err(io::Error::other(format!("Concurrent replacement. Check {folder}/output for the displaced entry")))
}

#[cfg(windows)]
fn replace(dir: &Dir, name: &OsStr, stage: &Dir, old: &FileIdentity, output: &same_file::Handle, folder: &str) -> io::Result<()> {
    // Use the same handle-derived paths as cap-std. The open directories deny
    // delete sharing. Never resolve the caller's original parent path again.
    let parent = winx::file::get_file_path(&dir.try_clone()?.into_std_file())?;
    let private = winx::file::get_file_path(&stage.try_clone()?.into_std_file())?;
    let path = |p: std::path::PathBuf| p.into_os_string().into_string().map_err(|_| io::Error::other("Invalid Windows output path"));
    let target = path(parent.join(name))?;
    let staged = path(private.join("output"))?;
    let original = path(private.join("original"))?;
    // ReplaceFile backs up the entry it actually displaces. There is no
    // application-level move-aside window between removing and publishing.
    let swap = |from: &str, to: &str| winsafe::ReplaceFile(&target, from, Some(to), winsafe::co::REPLACEFILE::default());
    swap(&staged, &original).map_err(|e| io::Error::other(format!("Replacement failed. Check {folder}/original for recovery. {e}")))?;
    if entry(stage, OsStr::new("original")).is_ok_and(|id| id.as_ref() == Some(old)) {
        let _ = stage.remove_file("original");
        return Ok(());
    }
    if owns(dir, name, output) && swap(&original, &staged).is_ok() && owns(stage, OsStr::new("output"), output) {
        return Err(io::Error::other("The destination changed during publication"));
    }
    Err(io::Error::other(format!("Concurrent replacement. Check {folder}/original and {folder}/output for recovery")))
}

#[cfg(not(any(target_os = "linux", target_vendor = "apple", windows)))]
fn replace(_: &Dir, _: &OsStr, _: &Dir, _: &FileIdentity, _: &same_file::Handle, _: &str) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "Cannot safely replace this entry. Choose a new filename."))
}

#[cfg(any(target_os = "linux", target_vendor = "apple", windows))]
#[test]
fn replacement_checks_the_actual_displaced_entry() {
    let temp = tempfile::tempdir().unwrap();
    let dir = Dir::open_ambient_dir(temp.path(), cap_std::ambient_authority()).unwrap();
    let report = OsStr::new("report.pdf");
    dir.write(report, b"previous").unwrap();
    let old = entry(&dir, report).unwrap().unwrap();
    dir.create_dir("stage").unwrap();
    let stage = dir.open_dir("stage").unwrap();
    // Use the production staging handle. A read-open would conflict with
    // the exclusive replacement open performed by ReplaceFile on Windows.
    let file = super::atomic_write(&stage, OsStr::new("output"), b"pdf", dir.metadata(report)).unwrap();
    // A workbook takes the public name after the final preflight.
    dir.rename(report, &dir, "previous").unwrap();
    dir.write(report, b"workbook").unwrap();
    let error = replace(&dir, report, &stage, &old, &file, "stage").unwrap_err();
    assert_eq!(error.to_string(), "The destination changed during publication");
    assert_eq!(dir.read(report).unwrap(), b"workbook");
    assert_eq!(stage.read("output").unwrap(), b"pdf");
    dir.rename("previous", &dir, report).unwrap();
    replace(&dir, report, &stage, &old, &file, "stage").unwrap();
    assert_eq!(dir.read(report).unwrap(), b"pdf");
}

#[cfg(any(target_os = "linux", target_vendor = "apple", windows))]
#[test]
fn guarded_replacement_can_repeat_while_the_previous_identity_is_held() {
    let temp = tempfile::tempdir().unwrap();
    let report = temp.path().join("report.pdf");
    let path = report.to_str().unwrap();
    std::fs::write(&report, b"original").unwrap();
    let mut held = Vec::new();
    for content in [b"first".as_slice(), b"second"] {
        let mut target = super::WriteTarget::prepare(path).unwrap();
        target.guard_entry().unwrap();
        held.push(target.write_identified(content).unwrap());
        assert_eq!(std::fs::read(&report).unwrap(), content);
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
    }
    drop(held);
}
