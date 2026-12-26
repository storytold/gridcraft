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

#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
fn replace(dir: &Dir, name: &OsStr, stage: &Dir, old: &FileIdentity, _output: &same_file::Handle, folder: &str) -> io::Result<()> {
    // Without exchange, move into our empty staging directory first.
    // Both publication and restoration must refuse a new arrival.
    dir.rename(name, stage, "original")?;
    let result = if entry(stage, OsStr::new("original")).is_ok_and(|id| id.as_ref() == Some(old)) {
        stage.hard_link("output", dir, name)
    } else {
        Err(io::Error::other("The destination changed during publication"))
    };
    if result.is_err()
        && let Err(e) = stage.hard_link("original", dir, name)
    {
        return Err(io::Error::other(format!("Could not restore destination. Recover {folder}/original: {e}")));
    }
    let _ = stage.remove_file("original");
    result
}

#[test]
fn replacement_checks_the_actual_displaced_entry() {
    let temp = tempfile::tempdir().unwrap();
    let dir = Dir::open_ambient_dir(temp.path(), cap_std::ambient_authority()).unwrap();
    let report = OsStr::new("report.pdf");
    dir.write(report, b"previous").unwrap();
    let old = entry(&dir, report).unwrap().unwrap();
    dir.create_dir("stage").unwrap();
    let stage = dir.open_dir("stage").unwrap();
    stage.write("output", b"pdf").unwrap();
    let file = same_file::Handle::from_file(stage.open("output").unwrap().into_std()).unwrap();
    // A workbook takes the public name after the final preflight.
    dir.rename(report, &dir, "previous").unwrap();
    dir.write(report, b"workbook").unwrap();
    assert!(replace(&dir, report, &stage, &old, &file, "stage").is_err());
    assert_eq!(dir.read(report).unwrap(), b"workbook");
    assert_eq!(stage.read("output").unwrap(), b"pdf");
    dir.rename("previous", &dir, report).unwrap();
    replace(&dir, report, &stage, &old, &file, "stage").unwrap();
    assert_eq!(dir.read(report).unwrap(), b"pdf");
}
