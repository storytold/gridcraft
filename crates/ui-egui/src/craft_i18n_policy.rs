use std::path::{Path, PathBuf};

pub fn check_checkout(checkout: &Path) -> Result<(), String> {
    if !checkout.is_absolute() {
        return Err(format!("{} is not an absolute craft-i18n checkout", checkout.display()));
    }
    let root = checkout.canonicalize().map_err(|error| format!("{}: {error}", checkout.display()))?;
    let locales = root.join("locales");
    if !locales.exists() {
        return Ok(());
    }
    let locales = inside(&root, &locales)?;
    let entries = std::fs::read_dir(&locales).map_err(|error| format!("{}: {error}", locales.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("{}: {error}", locales.display()))?;
        let path = entry.path();
        if !path.is_dir() {
            if std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
                let _ = inside(&root, &path)?;
            }
            continue;
        }
        let locale = inside(&root, &path)?;
        for catalog in ["common.tsv", "gridcraft.tsv"] {
            let path = locale.join(catalog);
            if path.exists() || std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
                let _ = inside(&root, &path)?;
            }
        }
    }
    Ok(())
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
        loop {
            let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
            let parent = std::env::temp_dir().join(format!("gridcraft-i18n-{name}-{}-{suffix}", std::process::id()));
            if fs::create_dir(&parent).is_ok() {
                let root = parent.join("checkout");
                fs::create_dir(&root).unwrap();
                return (parent, root);
            }
        }
    }

    #[test]
    fn rejects_catalog_paths_outside_checkout() {
        let (parent, root) = test_paths("outside");
        let outside = parent.join("outside.tsv");
        fs::write(&outside, "secret\tvalue\n").unwrap();
        assert!(check_checkout(&root).is_ok(), "empty checkout should be accepted");

        let result = inside(&root.canonicalize().unwrap(), &outside);
        assert!(result.is_err(), "outside catalog was accepted: {result:?}");

        fs::remove_dir_all(parent).unwrap();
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
        assert!(check_checkout(&root).is_err(), "checkout with an outside catalog symlink was accepted");

        fs::remove_dir_all(parent).unwrap();
    }
}
