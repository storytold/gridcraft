use std::path::{Path, PathBuf};

#[allow(dead_code)] // Also used by build.rs, which is a separate crate from xtask.
pub fn utf8_path(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| format!("catalog path is not valid UTF-8: {path:?}"))
}

pub fn inside(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let real = path.canonicalize().map_err(|error| format!("{}: {error}", path.display()))?;
    if real.starts_with(root) { Ok(real) } else { Err(format!("{} resolves outside the craft-i18n checkout {}", path.display(), root.display())) }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
    };

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn test_paths(name: &str) -> (PathBuf, PathBuf) {
        let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
        let parent = std::env::temp_dir().join(format!("gridcraft-i18n-{name}-{}-{suffix}", std::process::id()));
        let root = parent.join("checkout");
        fs::create_dir_all(&root).unwrap();
        (parent, root)
    }

    #[test]
    fn rejects_catalog_paths_outside_checkout() {
        let (parent, root) = test_paths("outside");
        let outside = parent.join("outside.tsv");
        fs::write(&outside, "secret\tvalue\n").unwrap();

        let result = inside(&root.canonicalize().unwrap(), &outside);
        assert!(result.is_err(), "outside catalog was accepted: {result:?}");

        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn rejects_paths_that_cannot_be_passed_to_include_str() {
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(std::ffi::OsString::from_vec(vec![0xff]))
        };
        #[cfg(windows)]
        let path = {
            use std::os::windows::ffi::OsStringExt;
            PathBuf::from(std::ffi::OsString::from_wide(&[0xd800]))
        };
        assert!(utf8_path(&path).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_catalog_symlinks_outside_checkout() {
        use std::os::unix::fs::symlink;

        let (parent, root) = test_paths("symlink");
        let outside = parent.join("outside.tsv");
        let link = root.join("locales/fr/gridcraft.tsv");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        fs::write(&outside, "secret\tvalue\n").unwrap();
        symlink(&outside, &link).unwrap();

        let result = inside(&root.canonicalize().unwrap(), &link);
        assert!(result.is_err(), "outside catalog symlink was accepted: {result:?}");

        fs::remove_dir_all(parent).unwrap();
    }
}
