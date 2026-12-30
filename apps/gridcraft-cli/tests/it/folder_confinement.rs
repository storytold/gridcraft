//! Real CLI startup checks; all synthetic fixtures are retained.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn base(label: &str) -> PathBuf {
    #[allow(clippy::disallowed_methods)] // Native-only filesystem fixture; retain every run.
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("gridcraft-cli-confinement-{label}-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(p.join("allowed")).unwrap();
    std::fs::create_dir_all(p.join("outside")).unwrap();
    std::fs::create_dir_all(p.join("out")).unwrap();
    std::fs::write(p.join("allowed/in.csv"), "inside,7\n").unwrap();
    std::fs::write(p.join("outside/in.csv"), "outside,91\n").unwrap();
    p
}
fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_gridcraft-cli")).args(args).stdin(Stdio::null()).output().unwrap()
}
/// Check the initial workbook against the read root before opening it.
#[test]
fn folder_confinement_cli_checks_initial_in_before_reading() {
    let p = base("startup");
    let root = p.join("allowed");
    let outside = p.join("outside/in.csv");
    let inside = root.join("in.csv");
    let out = p.join("out");
    let (r, w) = (root.to_str().unwrap(), out.to_str().unwrap());
    let denied = run(&["mcp", "--automation-read-root", r, "--automation-write-root", w, "--in", outside.to_str().unwrap()]);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("outside the read root"));
    let allowed = run(&["mcp", "--automation-read-root", r, "--automation-write-root", w, "--in", inside.to_str().unwrap()]);
    assert!(allowed.status.success(), "{}", String::from_utf8_lossy(&allowed.stderr));
    let inline = format!("--automation-read-root={}", root.display());
    let inline_w = format!("--automation-write-root={}", out.display());
    assert!(run(&["mcp", &inline, &inline_w, "--in", inside.to_str().unwrap()]).status.success());
    // A headless session needs both folders: a read root alone is refused before `--in` is opened.
    let read_only = run(&["mcp", "--automation-read-root", r, "--in", inside.to_str().unwrap()]);
    assert!(!read_only.status.success());
    assert!(String::from_utf8_lossy(&read_only.stderr).contains("--automation-write-root is missing"));
}
/// Verify usage errors and successful startup through the standalone binary.
#[test]
fn headless_mcp_refuses_to_start_without_both_roots() {
    let p = base("roots");
    let read = p.join("allowed");
    let write = p.join("outside");
    let inside = read.join("in.csv");
    let read = read.to_str().unwrap();
    let write = write.to_str().unwrap();
    for (args, missing) in [
        (vec!["mcp", "--headless"], "are missing"),
        (vec!["mcp", "--in", inside.to_str().unwrap()], "are missing"),
        (vec!["mcp", "--sample", "sales"], "are missing"),
        (vec!["mcp", "--region", "en-US"], "are missing"),
        (vec!["mcp", "--headless", "--automation-read-root", read], "--automation-write-root is missing"),
        (vec!["mcp", "--headless", "--automation-write-root", write], "--automation-read-root is missing"),
    ] {
        let output = run(&args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {stderr}");
        for expected in ["Usage:", "--automation-read-root", "--automation-write-root", missing] {
            assert!(stderr.contains(expected), "{args:?}: {stderr}");
        }
    }
    let started = run(&["mcp", "--headless", "--automation-read-root", read, "--automation-write-root", write]);
    assert!(started.status.success(), "{}", String::from_utf8_lossy(&started.stderr));
}

/// Missing launcher settings require explicit roots before plain MCP can fall back to headless.
/// `gridcraft_mcp::agents::settings_dir_for` uses only HOME on macOS, APPDATA on Windows,
/// and XDG_CONFIG_HOME or HOME elsewhere. It has no OS-profile fallback.
#[test]
fn mcp_without_a_settings_directory_requires_both_roots() {
    let p = base("missing-settings");
    let read = p.join("allowed");
    let write = p.join("outside");
    let output = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_gridcraft-cli"))
            .arg("mcp")
            .args(args)
            .env_remove("HOME")
            .env_remove("APPDATA")
            .env_remove("XDG_CONFIG_HOME")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let read = read.to_str().unwrap();
    let write = write.to_str().unwrap();
    for args in [&[][..], &["--automation-read-root", read], &["--automation-write-root", write]] {
        let denied = output(args);
        let stderr = String::from_utf8_lossy(&denied.stderr);
        assert_eq!(denied.status.code(), Some(1), "{args:?}: {stderr}");
        assert!(stderr.contains("no settings folder") && stderr.contains("--automation-read-root and --automation-write-root"), "{stderr}");
    }
    let started = output(&["--automation-read-root", read, "--automation-write-root", write]);
    assert!(started.status.success(), "{}", String::from_utf8_lossy(&started.stderr));
}

#[test]
fn folder_confinement_cli_rejects_ambiguous_or_unenforceable_configuration() {
    let p = base("options");
    let root = p.join("allowed");
    let r = root.to_str().unwrap();
    for args in [
        vec!["mcp", "--automation-read-root", r, "--automation-read-root", r],
        vec!["mcp", "--automation-write-root", r, "--automation-write-root", r],
        vec!["mcp", "--connect", "7979", "--automation-read-root", r],
        vec!["mcp", "--automation-read-root", ""],
        vec!["mcp", "--automation-read-root"],
        vec!["mcp", "--automation-read-root", "--sample", "sales"],
    ] {
        let o = run(&args);
        assert!(!o.status.success(), "{args:?}");
    }
    assert!(!run(&["mcp", "--automation-read-root", p.join("missing").to_str().unwrap()]).status.success());
    assert!(!run(&["mcp", "--automation-read-root", root.join("in.csv").to_str().unwrap()]).status.success());
}
