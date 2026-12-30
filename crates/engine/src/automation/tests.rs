use super::*;

/// The command list parses ids, groups and comments, and refuses typos, empty lists and oversized
/// text, so a bad list is an error and never a wider or narrower session than meant.
#[test]
fn command_lists_take_ids_and_groups_and_refuse_typos() {
    let l = CommandAllowlist::parse("cell.set, home.*\n# saving\nfile.save  # in place\n").unwrap();
    assert!(l.allows("cell.set") && l.allows("home.bold") && l.allows("file.save"));
    assert!(!l.allows("file.open") && !l.allows("homex.bold") && !l.allows("automate.runScript"));
    assert_eq!(l.describe(), vec!["cell.set", "file.save", "home.*"]);
    for bad in ["", "  # nothing\n", "cell.sett", "nope.*", "*", ".*", "home*", "ho*me.bold", "home.**"] {
        assert!(CommandAllowlist::parse(bad).is_err(), "{bad:?}");
    }
    assert!(CommandAllowlist::parse(&"x".repeat(MAX_LIST_BYTES + 1)).is_err());
}

/// A list is in force on a thread inside `confine` only, and ends with it, also when the scoped
/// work panics.
#[test]
fn a_thread_scope_is_in_force_inside_confine_only() {
    let list = Arc::new(CommandAllowlist::parse("cell.set").unwrap());
    assert!(check_command("file.open").is_ok());
    confine(Some(&list), || {
        assert!(check_command("cell.set").is_ok());
        let e = check_command("file.open").unwrap_err().to_string();
        assert!(e.contains("file.open") && e.contains("--allow-commands"), "{e}");
    });
    assert!(check_command("file.open").is_ok(), "the scope ends with confine");
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| confine(Some(&list), || panic!("inside the scope"))));
    assert!(panicked.is_err());
    assert!(check_command("file.open").is_ok(), "the scope ends even when the scoped work panics");
}

/// Scopes nest: an inner `confine(None)` lifts the list only inside itself.
#[test]
fn scopes_nest_and_restore() {
    let list = Arc::new(CommandAllowlist::parse("cell.set").unwrap());
    confine(Some(&list), || {
        confine(None, || assert!(check_command("file.open").is_ok()));
        assert!(check_command("file.open").is_err());
    });
}
