//! Nightly-v1 bootstrap backed by `craft-nightly`, selected before logging, updates, fonts or saved
//! state. Direct launches of a nightly build self-isolate into
//! `craft_nightly::canonical_profile_root("gridcraft")`, while ArtCraft Launcher may still pass
//! `--launch-profile nightly-v1 --profile-root <absolute> -- <files...>`. Stable launches keep
//! their original arguments and directory policy.

use std::ffi::OsString;

pub use craft_nightly::Profile;

/// Returns the process-wide profile installed by `craft_nightly::prepare_launch`, defaulting to
/// [`Profile::Stable`] before startup selection.
pub fn current() -> &'static Profile {
    craft_nightly::current().unwrap_or(&Profile::Stable)
}

/// Restores the `--` option terminator when `craft_nightly::parse_startup` consumed it after an
/// explicit `--launch-profile` / `--profile-root` header, so downstream argument parsing keeps
/// treating every launcher-supplied tail token (such as a file named `--control`) as a filename.
pub fn restore_launcher_separator(raw_args: &[OsString], passthrough_args: Vec<OsString>) -> Vec<OsString> {
    let separator_index = raw_args.len().checked_sub(passthrough_args.len() + 1);
    if let Some(index) = separator_index
        && raw_args.get(index).is_some_and(|arg| arg == "--")
    {
        return std::iter::once(OsString::from("--")).chain(passthrough_args).collect();
    }
    passthrough_args
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use craft_nightly::{
        BuildFlavor, NIGHTLY_V1_CONTRACT, Profile, ProfileError, StartupOptions, canonical_profile_root, launch_arguments, parse_startup,
    };

    use super::restore_launcher_separator;
    use crate::profile_root;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn absolute() -> &'static str {
        if cfg!(windows) { r"C:\NightlyData\profiles\gridcraft" } else { "/nightly-data/profiles/gridcraft" }
    }

    fn nightly() -> Vec<OsString> {
        launch_arguments(Path::new(absolute()), &[])
    }

    #[test]
    fn stable_arguments_and_directory_policy_are_unchanged() {
        let spec = profile_root::app_spec();
        for argv in [args(&[]), args(&["sales.xlsx"]), args(&["--control", "7979"]), args(&["--", "--launch-profile", "book.xlsx"])] {
            let launch = parse_startup(BuildFlavor::Stable, &spec, argv.iter().cloned(), &StartupOptions::default()).unwrap();
            assert_eq!(launch.profile, Profile::Stable);
            assert_eq!(restore_launcher_separator(&argv, launch.passthrough_args), argv);
        }
    }

    #[test]
    fn direct_nightly_launch_self_isolates_into_canonical_root_and_preserves_args() {
        let spec = profile_root::app_spec();
        let expected_root = canonical_profile_root("gridcraft").expect("canonical root");
        let argv = args(&["sales.xlsx", "--sample", "budget"]);
        let launch = parse_startup(BuildFlavor::NightlyV1, &spec, argv.iter().cloned(), &StartupOptions::default()).unwrap();
        assert_eq!(launch.profile, Profile::NightlyV1(expected_root));
        assert!(launch.profile.is_nightly());
        assert_eq!(restore_launcher_separator(&argv, launch.passthrough_args), argv);
    }

    #[test]
    fn exact_selector_and_root_are_parsed_without_reinterpreting_file_names() {
        let spec = profile_root::app_spec();
        let mut argv = nightly();
        argv.extend(args(&["--profile-root", "a file with spaces.xlsx", "--version"]));
        let launch = parse_startup(BuildFlavor::NightlyV1, &spec, argv.iter().cloned(), &StartupOptions::default()).unwrap();
        assert_eq!(launch.profile, Profile::NightlyV1(PathBuf::from(absolute())));
        assert_eq!(
            restore_launcher_separator(&argv, launch.passthrough_args),
            args(&["--", "--profile-root", "a file with spaces.xlsx", "--version"])
        );
    }

    #[test]
    fn stable_build_refuses_nightly_launch_flags() {
        let spec = profile_root::app_spec();
        let result = parse_startup(BuildFlavor::Stable, &spec, nightly(), &StartupOptions::default());
        assert!(matches!(result, Err(ProfileError::NightlyFlagsInStableBuild)));
    }

    #[test]
    fn missing_duplicate_unknown_and_misplaced_profile_arguments_are_refused() {
        let spec = profile_root::app_spec();
        for argv in [
            args(&["--launch-profile", NIGHTLY_V1_CONTRACT]),
            args(&["--profile-root", absolute()]),
            args(&["--launch-profile", "future-v2", "--profile-root", absolute(), "--"]),
            args(&["--launch-profile", NIGHTLY_V1_CONTRACT, "--launch-profile", NIGHTLY_V1_CONTRACT, "--profile-root", absolute(), "--"]),
            args(&["--launch-profile", NIGHTLY_V1_CONTRACT, "--profile-root", absolute(), "--profile-root", absolute(), "--"]),
            args(&["--launch-profile", NIGHTLY_V1_CONTRACT, "--profile-root", "", "--"]),
            args(&["--launch-profile", NIGHTLY_V1_CONTRACT, "--profile-root", absolute(), "sales.xlsx", "--profile-root", absolute()]),
            args(&["sales.xlsx", "--launch-profile", NIGHTLY_V1_CONTRACT, "--profile-root", absolute()]),
        ] {
            assert!(parse_startup(BuildFlavor::NightlyV1, &spec, argv.clone(), &StartupOptions::default()).is_err(), "{argv:?}");
        }
    }

    #[test]
    fn launcher_version_queries_are_recognized_without_touching_the_profile() {
        let spec = profile_root::app_spec();
        for argv in [
            args(&["--version"]),
            args(&["-V"]),
            args(&["--launch-profile", NIGHTLY_V1_CONTRACT, "--profile-root", absolute(), "--version"]),
            args(&["--profile-root", absolute(), "--launch-profile", NIGHTLY_V1_CONTRACT, "-V"]),
            launch_arguments(Path::new(absolute()), &args(&["--version"])),
            launch_arguments(Path::new(absolute()), &args(&["-V"])),
        ] {
            let launch = parse_startup(BuildFlavor::NightlyV1, &spec, argv.clone(), &StartupOptions::default()).unwrap();
            assert!(launch.is_version_query(), "{argv:?}");
        }
        for argv in [
            args(&["--launch-profile", NIGHTLY_V1_CONTRACT, "--profile-root", absolute(), "--help"]),
            args(&["--launch-profile", NIGHTLY_V1_CONTRACT, "--profile-root", absolute(), "--control", "7979", "--version"]),
            launch_arguments(Path::new(absolute()), &args(&["sales.xlsx", "--version"])),
        ] {
            let launch = parse_startup(BuildFlavor::NightlyV1, &spec, argv.clone(), &StartupOptions::default()).unwrap();
            assert!(!launch.is_version_query(), "{argv:?}");
        }
    }
}
