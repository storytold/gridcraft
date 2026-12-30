//! `cargo xtask i18n-report`: the interface strings each language doesn't translate yet, read from
//! the catalogs in `crates/ui-egui/src/i18n/`. A string a catalog lacks shows in English, so the
//! report always succeeds; `cargo xtask ci` runs it first so the list shows in the gate log.
//!
//! The reference set is every key any catalog translates. A catalog is a source file with a
//! `fn translate`; its keys are the string literals that start a match arm (`"key" => …`) or open a
//! table row (`("key", …)`). With `CRAFT_I18N_DIR` set, the shared craft-i18n catalogs count too, as
//! the app falls back to them; that needs the `engine` feature, and without it the report says they
//! are not counted. With the `engine` feature it also lists function help rows keyed by
//! English the function catalog no longer has: those show the English help. It also inventories
//! the per-argument help of the Function Arguments dialog (`params::described`), whose English
//! sentences are translation keys of the interface catalogs, and counts what each catalog lacks.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// Missing keys listed per language; the rest are counted.
const LIST_CAP: usize = 50;

pub fn run(root: &Path) -> Result<(), String> {
    let dir = root.join("crates/ui-egui/src/i18n");
    let mut catalogs = BTreeMap::new();
    let mut help = BTreeMap::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) => {
            println!("i18n-report: can't read {}: {e}", dir.display());
            return Ok(());
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(stem) = path.file_stem().and_then(std::ffi::OsStr::to_str).map(str::to_owned) else { continue };
        if path.extension().and_then(std::ffi::OsStr::to_str) != Some("rs") {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(&path) else { continue };
        if let Some(language) = stem.strip_suffix("_functions") {
            help.insert(language.to_owned(), catalog_keys(&source));
        } else if source.contains("fn translate(") {
            catalogs.insert(stem, catalog_keys(&source));
        }
    }
    if let Some(checkout) = std::env::var_os("CRAFT_I18N_DIR").filter(|dir| !dir.is_empty()) {
        let source = dir.with_extension("rs");
        match std::fs::read_to_string(&source) {
            Ok(languages) => print!("{}", count_shared(&mut catalogs, Path::new(&checkout), &languages)),
            Err(e) => println!("i18n-report: the craft-i18n catalogs are not counted: can't read {}: {e}", source.display()),
        }
    }
    print!("{}", render(&catalogs));
    print!("{}", function_help(&help));
    print!("{}", argument_help(&catalogs));
    Ok(())
}

/// Counts the shared catalogs in `checkout` as the app does. Returns a note for the report when it
/// can't: a build drops the whole checkout when one catalog can't be read, so none is counted.
#[cfg(feature = "engine")]
fn count_shared(catalogs: &mut BTreeMap<String, BTreeSet<String>>, checkout: &Path, languages: &str) -> String {
    match shared_catalogs(checkout, languages) {
        Ok(shared) => {
            add_shared(catalogs, &shared);
            String::new()
        }
        Err(e) => format!("i18n-report: the craft-i18n catalogs in CRAFT_I18N_DIR are not counted: {e}\n"),
    }
}

/// A build without the engine has no craft-i18n parser, so it leaves the shared catalogs out.
#[cfg(not(feature = "engine"))]
fn count_shared(_: &mut BTreeMap<String, BTreeSet<String>>, _: &Path, _: &str) -> String {
    "i18n-report: the craft-i18n catalogs in CRAFT_I18N_DIR are not counted: xtask was built without the `engine` feature. \
     A string listed as missing may be translated there.\n"
        .to_owned()
}

/// One language's rows in craft-i18n, as `context|label` keys.
#[cfg(feature = "engine")]
struct Shared {
    /// `common.tsv`, the rows every Craft app shares.
    common: BTreeSet<String>,
    /// `gridcraft.tsv`.
    app: BTreeSet<String>,
}

/// The craft-i18n catalogs of the languages `i18n.rs` (`languages`) has a code for. `pt-br` also has
/// the rows of `pt`, the locale the app's lookup falls back to. `craft-i18n-build` picks and checks
/// the files, as in the app's build, so a checkout the build drops (a relative path, a catalog that
/// is too large or can't be read) is an error here.
#[cfg(feature = "engine")]
fn shared_catalogs(checkout: &Path, languages: &str) -> Result<BTreeMap<String, Shared>, String> {
    // The helper also writes the table a build includes, which the report has no use for. The folder
    // must be new, so nothing planted in a shared temporary folder is written through.
    let scratch = std::env::temp_dir().join(format!("gridcraft-i18n-report-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir(&scratch).map_err(|e| format!("cannot create {}: {e}", scratch.display()))?;
    let locales = craft_i18n_build::Catalogs::new("gridcraft").dir(checkout).required(true).write(scratch.join("craft_i18n.rs"));
    let _ = std::fs::remove_dir_all(&scratch);
    let mut found = BTreeMap::new();
    for locale in locales.map_err(|e| e.to_string())? {
        let rows = (shared_rows(locale.shared.as_deref())?, shared_rows(locale.app.as_deref())?);
        found.insert(locale.code, rows);
    }
    let mut out = BTreeMap::new();
    for (locale, (common, app)) in &found {
        let code = match locale.as_str() {
            "pt-br" => "pt",
            "zh-hans" => "zh",
            "zh-hant" => "zh_hant",
            "sr-latn" => "sr",
            "pt" | "zh" | "sr" => continue,
            other => other,
        };
        let Some(app) = app else { continue };
        if !languages.contains(&format!("=> \"{code}\"")) && !(code == "zh_hant" && languages.contains("=> \"zh-hant\"")) {
            continue;
        }
        let mut shared = Shared { common: common.clone().unwrap_or_default(), app: app.clone() };
        if let Some((common, app)) = found.get("pt").filter(|_| locale == "pt-br") {
            shared.common.extend(common.iter().flatten().cloned());
            shared.app.extend(app.iter().flatten().cloned());
        }
        out.insert(code.to_owned(), shared);
    }
    Ok(out)
}

/// The labels of the catalog at `path`, or `None` when there is none: a locale need not have both.
#[cfg(feature = "engine")]
fn shared_rows(path: Option<&Path>) -> Result<Option<BTreeSet<String>>, String> {
    let Some(path) = path else { return Ok(None) };
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(Some(tsv_keys(&text)))
}

/// The interface labels of a craft-i18n catalog, read with the app's own parser, so a row the app
/// would skip does not count. Rows under a reserved `@` context are not interface labels.
#[cfg(feature = "engine")]
fn tsv_keys(text: &str) -> BTreeSet<String> {
    // The number of plural forms only matters to the reserved plural rows.
    let (rows, _) = craft_i18n::catalog::parse(text, 1);
    rows.into_iter()
        .filter(|row| !row.context.starts_with('@'))
        .map(|row| if row.context.is_empty() { row.source } else { format!("{}|{}", row.context, row.source) })
        .collect()
}

/// Adds to each catalog the known keys its shared catalogs answer, by their own row or the label's
/// plain one. A label only craft-i18n's `gridcraft.tsv` has is a known key too.
#[cfg(feature = "engine")]
fn add_shared(catalogs: &mut BTreeMap<String, BTreeSet<String>>, shared: &BTreeMap<String, Shared>) {
    let mut known: BTreeSet<String> = catalogs.values().flatten().cloned().collect();
    known.extend(shared.values().flat_map(|s| &s.app).cloned());
    known.extend(argument_help_keys());
    for (language, rows) in shared {
        let has = |key: &str| rows.app.contains(key) || rows.common.contains(key);
        let answered = known.iter().filter(|key| has(key) || key.rsplit_once('|').is_some_and(|(_, label)| has(label)));
        catalogs.entry(language.clone()).or_default().extend(answered.cloned());
    }
}

/// Per language: how many reference keys it lacks, then the first [`LIST_CAP`] of them.
pub fn render(catalogs: &BTreeMap<String, BTreeSet<String>>) -> String {
    let reference: BTreeSet<&String> = catalogs.values().flatten().collect();
    let mut out =
        format!("i18n-report: {} interface strings across {} catalogs; a string a catalog lacks shows in English\n", reference.len(), catalogs.len());
    for (language, keys) in catalogs {
        let missing: Vec<&&String> = reference.iter().filter(|key| !keys.contains(key.as_str())).collect();
        let _ = writeln!(out, "  {language}: {} missing", missing.len());
        list(&mut out, missing.iter().map(|key| key.as_str()), missing.len());
    }
    out
}

fn list<'a>(out: &mut String, keys: impl Iterator<Item = &'a str>, count: usize) {
    for key in keys.take(LIST_CAP) {
        let _ = writeln!(out, "      {key:?}");
    }
    if count > LIST_CAP {
        let _ = writeln!(out, "      … and {} more", count - LIST_CAP);
    }
}

/// Function help rows whose English the function catalog no longer has (an English description
/// reworded, an argument renamed).
#[cfg(feature = "engine")]
fn function_help(help: &BTreeMap<String, BTreeSet<String>>) -> String {
    let catalog = gridcraft_engine::cmd::formulas::function_list();
    let mut known: BTreeSet<&str> = catalog.iter().filter_map(|f| f["description"].as_str()).collect();
    known.extend(catalog.iter().filter_map(|f| f["signature"].as_str()).flat_map(argument_names));
    let mut out = String::new();
    for (language, keys) in help {
        let stale: Vec<&str> = keys.iter().map(String::as_str).filter(|key| !known.contains(key)).collect();
        let _ = writeln!(out, "  {language} function help: {} rows, {} keyed by English the function catalog no longer has", keys.len(), stale.len());
        list(&mut out, stale.iter().copied(), stale.len());
    }
    out
}

/// The English per-argument help sentences of the Function Arguments dialog, each a key that
/// `Language::tr` looks up in the interface catalogs, whether or not any catalog has a row for it.
#[cfg(feature = "engine")]
pub fn argument_help_keys() -> BTreeSet<String> {
    use gridcraft_engine::functions::params;
    params::described().filter_map(|(function, param)| params::describe(function, param)).map(str::to_owned).collect()
}

#[cfg(not(feature = "engine"))]
pub fn argument_help_keys() -> BTreeSet<String> {
    BTreeSet::new()
}

/// Per language: how many per-argument help sentences it has no row for (they show in English).
fn argument_help(catalogs: &BTreeMap<String, BTreeSet<String>>) -> String {
    let keys = argument_help_keys();
    if keys.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "  function argument help: {} English keys from crates/functions/src/params.rs, translated through the interface catalogs\n",
        keys.len()
    );
    for (language, have) in catalogs {
        let _ = writeln!(out, "    {language}: {} missing", keys.iter().filter(|key| !have.contains(key.as_str())).count());
    }
    for key in &keys {
        let _ = writeln!(out, "      {key:?}");
    }
    out
}

#[cfg(not(feature = "engine"))]
fn function_help(_: &BTreeMap<String, BTreeSet<String>>) -> String {
    String::new()
}

/// `SUM(number1, [number2], ...)` -> `number`, `number`: brackets, index and `...` dropped.
#[cfg(feature = "engine")]
fn argument_names(signature: &str) -> Vec<&str> {
    let Some(inner) = signature.split_once('(').and_then(|(_, rest)| rest.strip_suffix(')')) else { return Vec::new() };
    inner
        .split(", ")
        .map(|arg| {
            let arg = arg.strip_prefix('[').unwrap_or(arg);
            let arg = arg.strip_suffix(']').unwrap_or(arg);
            arg.trim_end_matches(|c: char| c.is_ascii_digit())
        })
        .filter(|name| !name.is_empty() && *name != "...")
        .collect()
}

/// The keys of one catalog source: string literals that start a match arm or open a table row.
/// Comments and the test module are skipped.
pub fn catalog_keys(source: &str) -> BTreeSet<String> {
    let source = source.split("#[cfg(test)]").next().unwrap_or(source);
    let mut keys = BTreeSet::new();
    for (value, start, end) in literals(source) {
        let before = source.get(..start).unwrap_or("").trim_end();
        let after = source.get(end..).unwrap_or("").trim_start();
        if after.starts_with("=>") || (before.ends_with('(') && after.starts_with(',')) {
            keys.insert(value);
        }
    }
    keys
}

/// The character a `\u{...}` escape stands for, if it names a valid code point.
fn unicode_escape(chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>) -> Option<char> {
    let mut hex = String::new();
    for (_, c) in chars.by_ref() {
        match c {
            '}' => break,
            '{' => {}
            c => hex.push(c),
        }
    }
    u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
}

/// The value of a string literal whose opening quote was just read, and the byte offset past
/// its closing quote (`len`, the source's length, when it is never closed).
fn string_literal(chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>, len: usize) -> (String, usize) {
    let mut value = String::new();
    let mut end = len;
    while let Some((j, c)) = chars.next() {
        match c {
            '"' => {
                end = j + 1;
                break;
            }
            '\\' => match chars.next().map(|(_, c)| c) {
                Some('n') => value.push('\n'),
                Some('t') => value.push('\t'),
                Some('r') => value.push('\r'),
                Some('0') => value.push('\0'),
                Some(c @ ('\\' | '"' | '\'')) => value.push(c),
                Some('u') => {
                    if let Some(c) = unicode_escape(chars) {
                        value.push(c);
                    }
                }
                // A line continuation skips the newline and the next line's indentation.
                Some('\n') => {
                    while chars.peek().is_some_and(|(_, c)| c.is_whitespace()) {
                        chars.next();
                    }
                }
                _ => {}
            },
            c => value.push(c),
        }
    }
    (value, end)
}

/// Every string literal outside `//` comments: its decoded value, and the byte range from its
/// opening quote to just past its closing one.
fn literals(source: &str) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut chars = source.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '/' && source.get(i..).is_some_and(|rest| rest.starts_with("//")) {
            for (_, c) in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
            continue;
        }
        if c != '"' {
            continue;
        }
        let (value, end) = string_literal(&mut chars, source.len());
        out.push((value, i, end));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "engine")]
    #[test]
    fn the_argument_help_is_inventoried_without_any_catalog_row() {
        let sum = gridcraft_engine::functions::params::describe("SUM", "number").unwrap();
        assert!(argument_help_keys().contains(sum));
        let report = argument_help(&BTreeMap::from([("de".to_owned(), BTreeSet::new()), ("es".to_owned(), BTreeSet::from([sum.to_owned()]))]));
        let n = argument_help_keys().len();
        assert!(report.contains(&format!("{n} English keys")));
        assert!(report.contains(&format!("de: {n} missing")));
        assert!(report.contains(&format!("es: {} missing", n - 1)));
        assert!(report.contains(&format!("{sum:?}")));
        let keys: Vec<String> = argument_help_keys().into_iter().collect();
        assert!(keys.len() > LIST_CAP);
        let last = keys.last().unwrap();
        assert!(report.contains(&format!("{last:?}")));
        assert!(keys.iter().all(|key| report.contains(&format!("{key:?}"))));
        assert!(!report.contains("more"));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn shared_rows_count_as_translated_and_reserved_ones_do_not() {
        let rows = |common: &str, app: &str| Shared { common: tsv_keys(common), app: tsv_keys(app) };
        let key = |k: &str| k.to_owned();
        let mut catalogs =
            BTreeMap::from([("de".to_owned(), BTreeSet::from([key("Paste"), key("Sort|Column"), key("Top\nAlign"), key("Undo"), key("\\tag")]))]);
        let hi = rows("# note\n\tColumn\tx\n\tElsewhere\tx\n@id\tUndo\tx\n", "\tTop\\nAlign\tx\nTab\tInsert\tx\n\tUndo\t\n\t\\\\tag\tx\n");
        add_shared(&mut catalogs, &BTreeMap::from([("hi".to_owned(), hi)]));
        assert_eq!(catalogs["hi"], BTreeSet::from([key("Sort|Column"), key("Tab|Insert"), key("Top\nAlign"), key("\\tag")]));
        let report = render(&catalogs);
        assert!(report.contains("  hi: 2 missing\n      \"Paste\"\n      \"Undo\"\n"), "{report}");
        assert!(report.contains("  de: 1 missing\n      \"Tab|Insert\"\n"), "{report}");
    }

    #[test]
    fn a_checkout_is_counted_or_reported_as_not_counted() {
        let checkout = std::env::temp_dir().join(format!("gridcraft-i18n-report-{}", std::process::id()));
        for (file, text) in [
            ("hi/gridcraft.tsv", "\tPaste\tx\n"),
            ("pt-BR/gridcraft.tsv", "\tPaste\tx\n"),
            ("pt/common.tsv", "\tUndo\tx\n"),
            ("xx/gridcraft.tsv", ""),
        ] {
            let path = checkout.join("locales").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let own = BTreeMap::from([("de".to_owned(), BTreeSet::from(["Paste".to_owned(), "Undo".to_owned()]))]);
        let languages = "Self::Hi => \"hi\", Self::PtBr => \"pt\",";
        let mut catalogs = own.clone();
        let note = count_shared(&mut catalogs, &checkout, languages);
        // Not UTF-8, so it can't be read; and a language GridCraft doesn't have.
        std::fs::write(checkout.join("locales/xx/common.tsv"), [0xff]).unwrap();
        let mut rejected = own.clone();
        let rejected_note = count_shared(&mut rejected, &checkout, languages);
        std::fs::remove_dir_all(&checkout).unwrap();
        assert_eq!(rejected, own, "a checkout the build drops counts for nothing");
        assert!(rejected_note.contains("not counted"), "{rejected_note}");
        if cfg!(feature = "engine") {
            assert_eq!(note, "");
            assert_eq!(catalogs.keys().collect::<Vec<_>>(), ["de", "hi", "pt"]);
            assert_eq!(catalogs["hi"], BTreeSet::from(["Paste".to_owned()]));
            assert_eq!(catalogs["pt"], own["de"], "pt-br falls back to pt");
            assert!(rejected_note.contains("common.tsv"), "{rejected_note}");
            assert!(count_shared(&mut rejected, &checkout, languages).contains("no locales/ folder"), "a missing checkout is reported");
        } else {
            assert!(note.contains("not counted"), "{note}");
            assert_eq!(catalogs, own, "no language is listed with an empty catalog");
        }
    }

    /// A checkout with one Hindi row, under `target/` so that it has a relative path on any drive.
    #[cfg(feature = "engine")]
    fn hindi_checkout(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let checkout = Path::new("../target").join(format!("i18n-report-{name}-{}", std::process::id()));
        let catalog = checkout.join("locales/hi/gridcraft.tsv");
        std::fs::create_dir_all(catalog.parent().unwrap()).unwrap();
        std::fs::write(&catalog, "\tPaste\tx\n#").unwrap();
        (checkout, catalog)
    }

    #[cfg(feature = "engine")]
    #[test]
    fn a_relative_checkout_is_not_counted() {
        let (relative, _) = hindi_checkout("relative");
        let count = |checkout: &Path| {
            let mut catalogs = BTreeMap::new();
            let note = count_shared(&mut catalogs, checkout, "Self::Hi => \"hi\",");
            (catalogs.contains_key("hi"), note)
        };
        let from_absolute = count(&std::path::absolute(&relative).unwrap());
        let from_relative = count(&relative);
        std::fs::remove_dir_all(&relative).unwrap();
        assert_eq!(from_absolute, (true, String::new()));
        assert!(!from_relative.0, "the build drops a relative CRAFT_I18N_DIR");
        assert!(from_relative.1.contains("not counted") && from_relative.1.contains("absolute path"), "{}", from_relative.1);
    }

    #[cfg(feature = "engine")]
    #[test]
    fn a_checkout_with_an_oversize_catalog_is_not_counted() {
        let (relative, catalog) = hindi_checkout("oversize");
        let checkout = std::path::absolute(&relative).unwrap();
        // The row stays valid: the added bytes extend the comment after it.
        let count = |bytes: u64| {
            std::fs::File::options().write(true).open(&catalog).unwrap().set_len(bytes).unwrap();
            let mut catalogs = BTreeMap::new();
            let note = count_shared(&mut catalogs, &checkout, "Self::Hi => \"hi\",");
            (catalogs.contains_key("hi"), note)
        };
        let largest = count(craft_i18n_build::MAX_CATALOG_BYTES);
        let oversize = count(craft_i18n_build::MAX_CATALOG_BYTES + 1);
        std::fs::remove_dir_all(&checkout).unwrap();
        assert_eq!(largest, (true, String::new()));
        assert!(!oversize.0, "the build drops a checkout with an oversize catalog");
        assert!(oversize.1.contains("not counted") && oversize.1.contains("larger than"), "{}", oversize.1);
    }

    #[test]
    fn reads_match_arms_and_table_rows_and_lists_what_each_catalog_lacks() {
        let matched = r#"
pub(super) fn translate(text: &str) -> Option<&'static str> {
    Some(match text {
        "Paste" => "Einfügen", // "Commented" => "x",
        "Line\nbreak \"quoted\"" => {
            "Zeile"
        }
        _ => return None,
    })
}
#[cfg(test)]
mod tests { const T: &[(&str, &str)] = &[("Test only", "x")]; }
"#;
        let table = r#"
pub(super) const CORE: &[(&str, &str)] = &[
    ("Paste", "貼り付け"),
    (
        "Long \u{2026}",
        "長い",
    ),
];
pub(super) fn translate(text: &str) -> Option<&'static str> { None }
"#;
        let de = catalog_keys(matched);
        assert_eq!(de.iter().map(String::as_str).collect::<Vec<_>>(), ["Line\nbreak \"quoted\"", "Paste"]);
        let ja = catalog_keys(table);
        assert_eq!(ja.iter().map(String::as_str).collect::<Vec<_>>(), ["Long …", "Paste"]);

        let report = render(&BTreeMap::from([("de".to_owned(), de), ("ja".to_owned(), ja)]));
        assert!(report.starts_with("i18n-report: 3 interface strings across 2 catalogs"), "{report}");
        assert!(report.contains("  de: 1 missing\n      \"Long …\"\n"), "{report}");
        assert!(report.contains("  ja: 1 missing\n      \"Line\\nbreak \\\"quoted\\\"\"\n"), "{report}");
    }
}
