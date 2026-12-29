//! Public CLI validation with synthetic, contributor-authored catalog data.
#[cfg(feature = "engine")]
use std::path::PathBuf;
use std::process::Command;

#[test]
fn optional_checkout_is_not_required_by_report() {
    let output = Command::new(env!("CARGO_BIN_EXE_xtask")).arg("i18n-report").env_remove("CRAFT_I18N_DIR").output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[cfg(feature = "engine")]
#[test]
fn explicitly_invalid_configuration_and_placeholders_fail_public_report() {
    let root = fixture_root();
    std::fs::create_dir_all(root.0.join("locales/fr")).unwrap();
    std::fs::write(root.0.join("locales/fr/gridcraft.tsv"), "\tOpen {name}\tOuvrir\n").unwrap();
    for checkout in [PathBuf::from("relative-i18n"), root.0.clone()] {
        let output = Command::new(env!("CARGO_BIN_EXE_xtask")).arg("i18n-report").env("CRAFT_I18N_DIR", &checkout).output().unwrap();
        assert!(!output.status.success(), "invalid checkout accepted: {}", checkout.display());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("absolute") || stderr.contains("placeholders"), "{stderr}");
    }
    std::fs::write(root.0.join("locales/fr/gridcraft.tsv"), "\tOpen {name}\tOuvrir {name}\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_xtask")).arg("i18n-report").env("CRAFT_I18N_DIR", &root.0).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[cfg(feature = "engine")]
struct Root(PathBuf);
#[cfg(feature = "engine")]
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(feature = "engine")]
fn fixture_root() -> Root {
    let mut created = None;
    for attempt in 0..1000 {
        let path = std::env::temp_dir().join(format!("gridcraft-report-cli-{}-{attempt}", std::process::id()));
        match std::fs::create_dir(&path) {
            Ok(()) => {
                created = Some(path);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(error) => panic!("{error}"),
        }
    }
    Root(created.expect("unique fixture root"))
}

#[cfg(feature = "engine")]
#[test]
fn plain_and_message_templates_reduce_public_report_missing_equally() {
    let root = fixture_root();
    let locale = root.0.join("locales/hi");
    std::fs::create_dir_all(&locale).unwrap();
    let run = |row: &str, common: &str| {
        std::fs::write(locale.join("gridcraft.tsv"), row).unwrap();
        std::fs::write(locale.join("common.tsv"), common).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_xtask")).arg("i18n-report").env("CRAFT_I18N_DIR", &root.0).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let text = String::from_utf8(output.stdout).unwrap();
        let reference: usize =
            text.lines().find(|line| line.starts_with("i18n-report:")).unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        let missing: usize = text.lines().find(|line| line.starts_with("  hi:")).unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        let help: usize = text
            .split_once("function argument help:")
            .unwrap()
            .1
            .lines()
            .find(|line| line.starts_with("    hi:"))
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (reference, missing, help)
    };
    let empty = run("# Offered fixture\n", "");
    let plain = run("\tno sheet named `{sheet}`\tHI sheet absent `{sheet}`\n", "");
    let message = run("@msg\tno sheet named `{sheet}`\tHI sheet absent `{sheet}`\n", "");
    assert_eq!(plain.0, empty.0);
    assert_eq!(message.0, empty.0);
    assert_eq!(plain.1 + 1, empty.1);
    assert_eq!(message.1, plain.1);
    // Help is fully inventoried separately; a newly supplied common help row expands aggregate.
    let help = run("# Offered fixture\n", "\tWhich value to return, counting from 1.\tHI argument description\n");
    assert_eq!(help.0, empty.0 + 1);
    assert_eq!(help.1, empty.1);
    assert_eq!(help.2 + 1, empty.2);
}

#[cfg(feature = "engine")]
#[test]
fn generic_plain_formatter_covers_public_fixed_and_specific_keys() {
    let root = fixture_root();
    let locale = root.0.join("locales/hi");
    std::fs::create_dir_all(&locale).unwrap();
    let run = |app: &str, common: &str| {
        std::fs::write(locale.join("gridcraft.tsv"), app).unwrap();
        std::fs::write(locale.join("common.tsv"), common).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_xtask")).arg("i18n-report").env("CRAFT_I18N_DIR", &root.0).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let text = String::from_utf8(output.stdout).unwrap();
        let reference: usize =
            text.lines().find(|line| line.starts_with("i18n-report:")).unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        let missing: usize = text.lines().find(|line| line.starts_with("  hi:")).unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        (reference, missing)
    };
    let empty = run("# Offered app\n", "");
    let generic = "\tunexpected {token}\tHI {token}\n";
    for (app, common) in [(generic, ""), ("# Offered app\n", generic)] {
        let actual = run(app, common);
        assert_eq!(actual.0, empty.0);
        // Own generic key, fixed end-of-formula and specific unexpected-character key.
        assert_eq!(actual.1 + 3, empty.1);
    }
}
