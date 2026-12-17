//! `contributors/people.toml` is parsed by the build script at compile time; it must stay valid
//! TOML with one `[people.<login>]` table per contributor. A duplicate table key makes the whole
//! file fail to parse, and the build script then drops every name and shows usernames only.

#[test]
fn people_toml_parses() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contributors/people.toml");
    let source = std::fs::read_to_string(&path).expect("read contributors/people.toml");
    let parsed: toml::Table = source.parse().expect("contributors/people.toml must be valid TOML");
    let people = parsed.get("people").and_then(toml::Value::as_table).expect("[people] table");
    assert!(!people.is_empty(), "contributors/people.toml must list at least one person");
    assert!(people.values().all(|entry| entry.as_table().is_some()), "every people entry must be a table");
}
