//! GridCraft's nightly profile specification and control-directory boundary, backed by
//! `craft-nightly`. Every stable place a GridCraft build keeps user state or installs is fenced off
//! so the two channels can never share a file.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use craft_nightly::AppProfileSpec;

/// The subfolder of the profile the nightly control-channel token goes to, when one runs.
pub const CONTROL_DIR: &str = "Control";

const PROFILE_FOLDERS: [&str; 2] = [CONTROL_DIR, "logs"];

/// Returns GridCraft's `craft-nightly` isolation specification, preserving every stable data,
/// token, Flatpak, and installer boundary.
pub fn app_spec() -> AppProfileSpec {
    AppProfileSpec {
        app_id: "gridcraft",
        display_name: "GridCraft",
        stable_dir_names: &["gridcraft", "GridCraft"],
        stable_package_id: gridcraft_ui_egui::channel::APP_ID,
        nightly_package_id: gridcraft_ui_egui::channel::NIGHTLY_PACKAGE_ID,
        profile_root_env: None,
        forbidden_env_vars: &[],
        portable_markers: &[],
        folder_only_entries: &PROFILE_FOLDERS,
        extra_forbidden_roots: extra_forbidden_roots(|key| std::env::var_os(key)),
    }
}

fn non_empty_abs(env: &impl Fn(&str) -> Option<OsString>, key: &str) -> Option<PathBuf> {
    let value = env(key)?;
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    if path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir)) { Some(path) } else { None }
}

/// Platform-specific stable install, token, Flatpak, and macOS state paths beyond the standard OS
/// config/data/cache directories already fenced by `craft-nightly`.
fn extra_forbidden_roots(env: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        // `gridcraft_mcp`'s control-channel token folder and both MSI install folders
        // (`install-policy.wxi`).
        let mut roots = Vec::new();
        if let Some(local) = non_empty_abs(&env, "LOCALAPPDATA") {
            roots.push(local.join("Programs").join("ArtCraft").join("GridCraft"));
        }
        if let Some(profile) = non_empty_abs(&env, "USERPROFILE") {
            roots.push(profile.join(".gridcraft"));
        }
        for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = non_empty_abs(&env, key) {
                roots.push(base.join("ArtCraft").join("GridCraft"));
            }
        }
        roots
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut roots: Vec<PathBuf> = ["/usr/bin/gridcraft", "/usr/local/bin/gridcraft", "/opt/gridcraft"].into_iter().map(PathBuf::from).collect();
        // The stable Flatpak keeps its data in its own per-app folder.
        if let Some(home) = non_empty_abs(&env, "HOME") {
            roots.push(home.join(".var/app/ai.storyteller.gridcraft"));
        }
        roots
    }

    #[cfg(target_os = "macos")]
    {
        let mut roots = vec![PathBuf::from("/Applications/GridCraft.app")];
        if let Some(home) = non_empty_abs(&env, "HOME") {
            let library = home.join("Library");
            roots.push(library.join("Preferences/ai.storyteller.gridcraft.plist"));
            roots.push(library.join("Saved Application State/ai.storyteller.gridcraft.savedState"));
            roots.push(home.join("Applications/GridCraft.app"));
        }
        roots
    }

    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = env;
        Vec::new()
    }
}

fn absolute(path: PathBuf, label: &str) -> Result<PathBuf, String> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!("{label} must be absolute and contain no parent traversal"));
    }
    Ok(path)
}

/// Resolve existing ancestors before creating anything. A dangling link or an inaccessible
/// ancestor is not a missing directory that may be replaced or followed later.
fn canonical_future(path: &Path) -> Result<PathBuf, String> {
    let mut parent = path;
    let mut missing = Vec::new();
    loop {
        match std::fs::symlink_metadata(parent) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(parent.file_name().ok_or("the profile root has no existing ancestor")?.to_os_string());
                parent = parent.parent().ok_or("the profile root has no existing ancestor")?;
            }
            Err(error) => return Err(format!("cannot inspect the profile boundary: {error}")),
        }
    }
    let mut resolved = std::fs::canonicalize(parent).map_err(|e| format!("cannot resolve the profile boundary: {e}"))?;
    for part in missing.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

fn private_subdirectory(root: &Path, name: impl AsRef<Path>, label: &str) -> Result<PathBuf, String> {
    let chosen = canonical_future(&absolute(root.to_path_buf(), "the nightly profile root")?)?;
    let child = canonical_future(&chosen.join(name))?;
    if child == chosen || !child.starts_with(&chosen) {
        return Err(format!("the nightly {label} must stay inside its selected profile"));
    }
    match std::fs::symlink_metadata(&child) {
        Ok(metadata) if !metadata.file_type().is_dir() => {
            return Err(format!("the nightly {label} must be a directory, not a file or an alias"));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("cannot inspect the nightly {label}: {error}")),
    }
    Ok(child)
}

/// Where a nightly control-channel token goes: `<profile>/Control`, created lazily by
/// `gridcraft_mcp` if a control server is ever started. Resolving it never creates anything.
pub fn control_directory(root: &Path) -> Result<PathBuf, String> {
    private_subdirectory(root, CONTROL_DIR, "control folder")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use craft_nightly::{ProfileError, validate_and_prepare_root};

    use super::{CONTROL_DIR, PROFILE_FOLDERS, app_spec, control_directory, extra_forbidden_roots};

    struct TempDir {
        root: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = loop {
                let candidate =
                    std::env::temp_dir().join(format!("gridcraft-profile-{label}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
                match std::fs::create_dir(&candidate) {
                    Ok(()) => break std::fs::canonicalize(candidate).unwrap(),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("cannot create owned fixture: {error}"),
                }
            };
            Self { root }
        }

        fn path(&self) -> &Path {
            &self.root
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn failed_profile_preparation_does_not_start_with_stable() {
        let tmp = TempDir::new("file-root");
        let root = tmp.path().join("not-a-directory");
        std::fs::write(&root, b"an ordinary file").unwrap();
        let argv = craft_nightly::launch_arguments(&root, &[]);
        let result =
            craft_nightly::prepare_launch(craft_nightly::BuildFlavor::NightlyV1, &app_spec(), argv, &craft_nightly::StartupOptions::default());
        assert!(matches!(result, Err(ProfileError::NotADirectory(_))));
        assert_eq!(std::fs::read(&root).unwrap(), b"an ordinary file");
    }

    #[test]
    fn app_spec_preserves_gridcraft_identifiers_and_folder_entries() {
        let spec = app_spec();
        assert_eq!(spec.app_id, "gridcraft");
        assert_eq!(spec.display_name, "GridCraft");
        assert_eq!(spec.stable_dir_names, &["gridcraft", "GridCraft"]);
        assert_eq!(spec.stable_package_id, gridcraft_ui_egui::channel::APP_ID);
        assert_eq!(spec.nightly_package_id, gridcraft_ui_egui::channel::NIGHTLY_PACKAGE_ID);
        assert_eq!(spec.profile_root_env, None);
        assert!(spec.forbidden_env_vars.is_empty());
        assert!(spec.portable_markers.is_empty());
        assert_eq!(spec.folder_only_entries, &PROFILE_FOLDERS);
    }

    #[test]
    fn extra_forbidden_roots_include_platform_install_and_state_paths() {
        let tmp = TempDir::new("extra-roots");
        let home = tmp.path().join("home");
        let local = tmp.path().join("local");
        let program_files = tmp.path().join("program-files");
        let env: BTreeMap<&str, OsString> = [
            ("HOME", home.clone().into_os_string()),
            ("USERPROFILE", home.clone().into_os_string()),
            ("LOCALAPPDATA", local.clone().into_os_string()),
            ("ProgramFiles", program_files.clone().into_os_string()),
        ]
        .into_iter()
        .collect();
        let roots = extra_forbidden_roots(|key| env.get(key).cloned());

        #[cfg(target_os = "windows")]
        {
            assert!(roots.contains(&local.join("Programs").join("ArtCraft").join("GridCraft")));
            assert!(roots.contains(&home.join(".gridcraft")));
            assert!(roots.contains(&program_files.join("ArtCraft").join("GridCraft")));
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            assert!(roots.contains(&PathBuf::from("/usr/bin/gridcraft")));
            assert!(roots.contains(&PathBuf::from("/usr/local/bin/gridcraft")));
            assert!(roots.contains(&PathBuf::from("/opt/gridcraft")));
            assert!(roots.contains(&home.join(".var/app/ai.storyteller.gridcraft")));
        }
        #[cfg(target_os = "macos")]
        {
            assert!(roots.contains(&home.join("Library/Preferences/ai.storyteller.gridcraft.plist")));
            assert!(roots.contains(&home.join("Library/Saved Application State/ai.storyteller.gridcraft.savedState")));
            assert!(roots.contains(&home.join("Applications/GridCraft.app")));
            assert!(roots.contains(&PathBuf::from("/Applications/GridCraft.app")));
        }
        let _ = (&local, &program_files);
    }

    #[test]
    fn nightly_profile_reopens_after_saving_settings_and_enforces_folder_entries() {
        let tmp = TempDir::new("reopen");
        let private = tmp.path().join("nightly-profile");
        let spec = app_spec();

        assert_eq!(validate_and_prepare_root(&private, &spec).unwrap(), private);
        for name in ["ui.json", "prefs.json", "nightly-session.lock", "nightly-session.json"] {
            std::fs::write(private.join(name), b"saved profile data").unwrap();
        }
        for name in PROFILE_FOLDERS {
            std::fs::create_dir(private.join(name)).unwrap();
        }
        assert_eq!(validate_and_prepare_root(&private, &spec).unwrap(), private);
        assert_eq!(std::fs::read(private.join("ui.json")).unwrap(), b"saved profile data");

        for name in PROFILE_FOLDERS {
            let path = private.join(name);
            std::fs::remove_dir(&path).unwrap();
            std::fs::write(&path, b"not a directory").unwrap();
            assert!(
                matches!(validate_and_prepare_root(&private, &spec), Err(ProfileError::ExpectedDirectoryEntry(_))),
                "{name} must stay a directory"
            );
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
        }
    }

    #[test]
    fn extra_forbidden_root_overlap_and_traversal_are_refused() {
        let tmp = TempDir::new("forbidden");
        let forbidden = tmp.path().join("stable-boundary");
        let mut spec = app_spec();
        spec.extra_forbidden_roots.push(forbidden.clone());

        assert!(matches!(validate_and_prepare_root(&forbidden, &spec), Err(ProfileError::ForbiddenRootOverlap { .. })));
        assert!(matches!(validate_and_prepare_root(&forbidden.join("nightly"), &spec), Err(ProfileError::ForbiddenRootOverlap { .. })));
        assert!(!forbidden.exists());

        assert!(matches!(validate_and_prepare_root(Path::new("relative/profile"), &spec), Err(ProfileError::RelativeProfileRoot(_))));

        // On Windows, joining onto a canonical (verbatim) path resolves `..` before validation.
        // Append the native path text directly so the validator sees the parent component.
        let sep = std::path::MAIN_SEPARATOR;
        let mut traversal = tmp.path().to_path_buf();
        traversal.as_mut_os_string().push(format!("{sep}a{sep}..{sep}b"));
        assert!(traversal.components().any(|part| part == std::path::Component::ParentDir), "the test path must contain a literal '..'");
        assert!(matches!(validate_and_prepare_root(&traversal, &spec), Err(ProfileError::ParentTraversalInProfileRoot(_))));
    }

    #[test]
    fn the_control_folder_is_a_private_lazy_subfolder() {
        let tmp = TempDir::new("control");
        let private = validate_and_prepare_root(&tmp.path().join("nightly-profile"), &app_spec()).unwrap();
        let control = control_directory(&private).unwrap();
        assert!(control.starts_with(&private) && control != private);
        assert!(!control.exists(), "resolving it must not create it");
        assert_eq!(control.file_name().unwrap(), CONTROL_DIR);
    }

    #[cfg(unix)]
    #[test]
    fn a_control_folder_alias_cannot_redirect_the_token_outside_the_profile() {
        let tmp = TempDir::new("control-symlink");
        let outside = tmp.path().join("shared-tokens");
        std::fs::create_dir_all(&outside).unwrap();
        let private = tmp.path().join("nightly-control");
        std::fs::create_dir(&private).unwrap();
        std::os::unix::fs::symlink(&outside, private.join(CONTROL_DIR)).unwrap();

        assert!(control_directory(&private).is_err());
        assert!(matches!(validate_and_prepare_root(&private, &app_spec()), Err(ProfileError::SymlinkEntry(_))));
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    }
}
