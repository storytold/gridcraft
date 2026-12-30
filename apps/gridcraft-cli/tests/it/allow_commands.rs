//! `gridcraft-cli mcp --allow-commands` at startup, through the real binary: a flag without its
//! value, an unknown command, an oversized or streamed `@FILE`, a repeated flag and `--connect`
//! all stop the server before it serves; a good list starts it held to that list. The list needs
//! both folders as well, so every run here gives them.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A fresh folder for one test, with `in` and `out` inside it for the two automation roots.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gridcraft-it-allowlist-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("in")).unwrap();
    std::fs::create_dir_all(dir.join("out")).unwrap();
    dir
}

/// `mcp` with both roots of `dir` and `extra` after them. `output()` gives the child no stdin, so a
/// server that does start ends at once instead of waiting for a client.
fn mcp(dir: &Path, extra: &[&str]) -> Vec<String> {
    let mut args = vec![
        "mcp".to_string(),
        format!("--automation-read-root={}", dir.join("in").display()),
        format!("--automation-write-root={}", dir.join("out").display()),
    ];
    args.extend(extra.iter().map(|s| s.to_string()));
    args
}

fn cli(args: &[String]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gridcraft-cli")).args(args).output().unwrap()
}

/// The run must fail with `needle` on stderr, without ever having served.
fn refused(args: &[String], needle: &str) {
    let out = cli(args);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{args:?} should not start: {stderr}");
    assert!(stderr.contains(needle), "{args:?}: expected `{needle}` in: {stderr}");
    assert!(!stderr.contains("MCP server on stdio"), "{args:?} served: {stderr}");
}

/// A flag without its value, or given twice, never starts the server.
#[test]
fn a_flag_without_its_value_never_starts_the_server() {
    let dir = scratch("value");
    refused(&mcp(&dir, &["--allow-commands"]), "a value is required");
    refused(&mcp(&dir, &["--allow-commands="]), "the command list is empty");
    refused(&mcp(&dir, &["--allow-commands", ""]), "the command list is empty");
    refused(&mcp(&dir, &["--allow-commands", "--automation-read-root", "."]), "a value is required");
    refused(&mcp(&dir, &["--allow-commands", "home.*", "--allow-commands", "cell.set"]), "cannot be used multiple times");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--connect` before or after the flag doesn't get past the checks.
#[test]
fn connect_is_not_a_way_around_the_checks() {
    let dir = scratch("connect");
    refused(&["mcp", "--connect", "7979", "--allow-commands"].map(String::from), "a value is required");
    refused(&["mcp", "--allow-commands", "--connect", "7979"].map(String::from), "a value is required");
    refused(&["mcp", "--connect", "7979", "--allow-commands", "home.*"].map(String::from), "cannot be used with");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Unknown ids and malformed patterns stop the server at startup, as a usage error (status 2).
#[test]
fn unknown_commands_and_patterns_are_refused() {
    let dir = scratch("unknown");
    let out = cli(&mcp(&dir, &["--allow-commands", "cell.sett"]));
    assert_eq!(out.status.code(), Some(2), "{}", String::from_utf8_lossy(&out.stderr));
    refused(&mcp(&dir, &["--allow-commands", "cell.sett"]), "unknown command");
    refused(&mcp(&dir, &["--allow-commands", "nope.*"]), "matches no command");
    refused(&mcp(&dir, &["--allow-commands", "*"]), "--allow-commands");
    refused(&mcp(&dir, &["--allow-commands", "home*"]), "--allow-commands");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A list without both folders never starts the server, however the list is written: the list alone
/// never substitutes for the roots in headless mode.
#[test]
fn a_list_alone_does_not_start_a_headless_server() {
    let dir = scratch("alone");
    let only = |extra: &[&str]| extra.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    refused(&only(&["mcp", "--allow-commands", "home.bold"]), "headless MCP requires both");
    refused(
        &only(&["mcp", "--allow-commands", "home.bold", "--automation-read-root", &dir.join("in").display().to_string()]),
        "--automation-write-root is missing",
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An oversized `@FILE`, a folder, `/dev/zero` and a FIFO are refused without blocking.
#[test]
fn oversized_and_streamed_list_files_are_refused() {
    let dir = scratch("files");
    let big = dir.join("big.txt");
    // Valid ids up front, so only the size can be the reason.
    let mut text = String::from("home.bold\n");
    text.push_str(&"#".repeat(256 * 1024));
    std::fs::write(&big, text).unwrap();
    refused(&mcp(&dir, &["--allow-commands", &format!("@{}", big.display())]), "too long");
    refused(&mcp(&dir, &["--allow-commands", &format!("@{}", dir.display())]), "not a regular file");
    #[cfg(unix)]
    {
        refused(&mcp(&dir, &["--allow-commands", "@/dev/zero"]), "not a regular file");
        let fifo = dir.join("list");
        assert!(Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success()), "mkfifo");
        refused(&mcp(&dir, &["--allow-commands", &format!("@{}", fifo.display())]), "not a regular file");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A good `@FILE` list starts the server held to it, and the start line names what it may run.
#[test]
fn a_good_list_starts_the_server_held_to_it() {
    let dir = scratch("good");
    std::fs::write(dir.join("list.txt"), "# what the agent may do\nhome.bold\ncell.set, cell.get\n").unwrap();
    let out = cli(&mcp(&dir, &["--allow-commands", &format!("@{}", dir.join("list.txt").display())]));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("commands: cell.get, cell.set, home.bold"), "{stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}
