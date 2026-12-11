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
    std::fs::write(p.join("allowed/in.csv"), "inside,7\n").unwrap();
    std::fs::write(p.join("outside/in.csv"), "outside,91\n").unwrap();
    p
}
fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_gridcraft-cli")).args(args).stdin(Stdio::null()).output().unwrap()
}
#[test]
fn folder_confinement_cli_checks_initial_in_before_reading() {
    let p = base("startup");
    let root = p.join("allowed");
    let outside = p.join("outside/in.csv");
    let inside = root.join("in.csv");
    let r = root.to_str().unwrap();
    let denied = run(&["mcp", "--automation-read-root", r, "--automation-write-root", r, "--in", outside.to_str().unwrap()]);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("outside the read root"));
    let allowed = run(&["mcp", "--automation-read-root", r, "--automation-write-root", r, "--in", inside.to_str().unwrap()]);
    assert!(allowed.status.success(), "{}", String::from_utf8_lossy(&allowed.stderr));
    let inline = format!("--automation-read-root={r}");
    let inline_write = format!("--automation-write-root={r}");
    assert!(run(&["mcp", &inline, &inline_write, "--in", inside.to_str().unwrap()]).status.success());
}
#[test]
fn headless_mcp_refuses_to_start_without_both_roots() {
    let p = base("roots");
    let r = p.join("allowed");
    let r = r.to_str().unwrap();
    let inside = p.join("allowed/in.csv");
    for args in [
        vec!["mcp", "--headless"],
        vec!["mcp", "--in", inside.to_str().unwrap()],
        vec!["mcp", "--sample", "sales"],
        vec!["mcp", "--headless", "--automation-read-root", r],
        vec!["mcp", "--headless", "--automation-write-root", r],
    ] {
        let o = run(&args);
        assert!(!o.status.success(), "{args:?} started without both roots");
        let e = String::from_utf8_lossy(&o.stderr);
        assert!(e.contains("automation-read-root") && e.contains("automation-write-root"), "{args:?}: {e}");
    }
    let started = run(&["mcp", "--headless", "--automation-read-root", r, "--automation-write-root", r]);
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
