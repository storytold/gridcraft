//! `cargo xtask i18n-report`: the interface strings each language doesn't translate yet, read from
//! the catalogs in `crates/ui-egui/src/i18n/`. A string a catalog lacks shows in English, so
//! missing translations do not fail the report; `cargo xtask ci` runs it first.
//!
//! The reference set comes from `keys.rs`, plus any existing catalog key the inventory has not yet
//! recorded. A catalog is a source file with a `fn translate`; its keys are the string literals
//! that start a match arm (`"key" => …`) or open a table row (`("key", …)`). With the `engine` feature it also lists function help rows keyed by
//! English the function catalog no longer has: those show the English help. It also inventories
//! the per-argument help of the Function Arguments dialog (`params::described`), whose English
//! sentences are translation keys of the interface catalogs, and counts what each catalog lacks.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use craft_i18n::I18n;

#[path = "../../crates/ui-egui/src/craft_i18n_policy.rs"]
mod craft_i18n_policy;
#[path = "../../crates/ui-egui/src/i18n/messages.rs"]
mod messages;
use messages::MessageCatalog;

/// Missing keys listed per language; the rest are counted.
const LIST_CAP: usize = 50;

pub fn run(root: &Path) -> Result<(), String> {
    let dir = root.join("crates/ui-egui/src/i18n");
    let mut catalogs = BTreeMap::new();
    let mut help = BTreeMap::new();
    let inventory_path = dir.join("keys.rs");
    let source = std::fs::read_to_string(&inventory_path).map_err(|e| format!("can't read {}: {e}", inventory_path.display()))?;
    let mut inventory = inventory_keys(&source).map_err(|e| format!("{}: {e}", inventory_path.display()))?;
    let argument_help = argument_help_keys();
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
    inventory.extend(catalogs.values().flatten().cloned());
    let external = env::var_os("CRAFT_I18N_DIR").map(|dir| report_external(&PathBuf::from(dir), &inventory, &argument_help)).transpose()?;
    let has_external = external.is_some();
    if let Some(report) = external {
        print!("{report}");
    } else {
        print!("{}", render(&catalogs, &inventory));
    }
    print!("{}", function_help(&help));
    if !has_external {
        print!("{}", argument_help_legacy(&catalogs, &argument_help));
    }
    Ok(())
}

fn report_external(root: &Path, inventory: &BTreeSet<String>, argument_help: &BTreeSet<String>) -> Result<String, String> {
    if !root.is_absolute() {
        return Err("CRAFT_I18N_DIR must be an absolute path".into());
    }
    let root = root.canonicalize().map_err(|e| format!("can't resolve {}: {e}", root.display()))?;
    let locales_dir = craft_i18n_policy::inside(&root, &root.join("locales"))?;
    let entries = std::fs::read_dir(&locales_dir).map_err(|e| format!("can't read {}: {e}", locales_dir.display()))?;
    let mut locales = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| format!("can't read {}: {e}", locales_dir.display()))?.path();
        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("can't read {}: {error}", path.display())),
        };
        if !metadata.is_dir() {
            continue;
        }
        let Some(code) = path.file_name().and_then(std::ffi::OsStr::to_str).map(str::to_owned) else {
            return Err(format!("invalid locale directory name: {}", path.display()));
        };
        let path = craft_i18n_policy::inside(&root, &path)?;
        let app_path = path.join("gridcraft.tsv");
        let app_metadata = match std::fs::metadata(&app_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("can't read {}: {error}", app_path.display())),
        };
        if !app_metadata.is_file() || app_metadata.len() == 0 {
            continue;
        }
        let app_path = craft_i18n_policy::inside(&root, &app_path)?;
        craft_i18n_policy::utf8_path(&app_path)?;
        let common_path = path.join("common.tsv");
        let app = std::fs::read_to_string(&app_path).map_err(|e| format!("can't read {}: {e}", app_path.display()))?;
        let common_metadata = match std::fs::metadata(&common_path) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("can't read {}: {error}", common_path.display())),
        };
        let common = if common_metadata.is_some_and(|metadata| metadata.is_file()) {
            let common_path = craft_i18n_policy::inside(&root, &common_path)?;
            craft_i18n_policy::utf8_path(&common_path)?;
            std::fs::read_to_string(&common_path).map_err(|e| format!("can't read {}: {e}", common_path.display()))?
        } else {
            String::new()
        };
        locales.push((code, common, app));
    }
    locales.sort_by(|a, b| a.0.cmp(&b.0));
    let offered: Vec<_> = locales.iter().map(|(code, _, _)| code.as_str()).collect();
    let (i18n, mut problems) = I18n::from_owned(locales.clone(), &offered);
    problems.extend(i18n.check_all());
    if !problems.is_empty() {
        return Err(format!("invalid craft-i18n catalog rows:\n{}", problems.join("\n")));
    }
    let message_catalogs: Vec<_> = locales.iter().map(|(code, common, app)| MessageCatalog::new(code, common, app)).collect::<Result<_, String>>()?;
    let codes: Vec<_> = locales.into_iter().map(|(code, _, _)| code).collect();
    Ok(render_external(&i18n, &codes, &message_catalogs, inventory, argument_help))
}

fn render_external(
    i18n: &I18n,
    locales: &[String],
    message_catalogs: &[MessageCatalog],
    inventory: &BTreeSet<String>,
    argument_help: &BTreeSet<String>,
) -> String {
    let diagnostics = diagnostic_template_keys();
    let mut out = format!(
        "i18n-report: {} GridCraft interface strings across {} craft-i18n catalogs; missing external catalog coverage; the UI may use the Rust fallback (diagnostic templates use sampled probes)\n",
        inventory.len(),
        locales.len()
    );
    for code in locales {
        let Some(language) = i18n.from_code(code) else {
            let _ = writeln!(out, "  {code}: not offered by craft-i18n");
            continue;
        };
        let message_chain = message_catalog_chain(code, message_catalogs);
        let missing: Vec<_> =
            inventory.iter().filter(|key| !external_translation_exists_with_chain(i18n, language, key, &diagnostics, &message_chain)).collect();
        let _ = writeln!(out, "  {code}: {} missing", missing.len());
        list(&mut out, missing.iter().map(|key| key.as_str()), missing.len());
    }
    if !argument_help.is_empty() {
        let _ = writeln!(
            out,
            "  function argument help: {} English keys from crates/functions/src/params.rs, translated through the craft-i18n catalogs",
            argument_help.len()
        );
        for code in locales {
            let Some(language) = i18n.from_code(code) else { continue };
            let missing: Vec<_> = argument_help.iter().filter(|key| !has_row(i18n, language, key)).collect();
            let _ = writeln!(out, "    {code}: {} missing", missing.len());
            list(&mut out, missing.iter().map(|key| key.as_str()), missing.len());
        }
    }
    out
}

fn message_catalog_chain<'a>(code: &str, catalogs: &'a [MessageCatalog]) -> Vec<&'a MessageCatalog> {
    let parent = code.rsplit_once('-').filter(|(_, region)| {
        (region.len() == 2 && region.bytes().all(|byte| byte.is_ascii_alphabetic()))
            || (region.len() == 3 && region.bytes().all(|byte| byte.is_ascii_digit()))
    });
    std::iter::once(code)
        .chain(parent.map(|(parent, _)| parent))
        .filter_map(|code| catalogs.iter().find(|catalog| catalog.i18n.code(catalog.locale).eq_ignore_ascii_case(code)))
        .collect()
}

fn has_row(i18n: &I18n, language: craft_i18n::Lang, key: &str) -> bool {
    let (context, source) = key.rsplit_once('|').unwrap_or(("", key));
    i18n.get(language, context, source).is_some() || i18n.get(language, "", source).is_some()
}

fn external_translation_exists_with_chain(
    i18n: &I18n,
    language: craft_i18n::Lang,
    key: &str,
    diagnostics: &BTreeSet<String>,
    message_chain: &[&MessageCatalog],
) -> bool {
    if diagnostics.contains(key) && !matches!(key, "missing picture {target}" | "chart {target} has no supported plot and was skipped") {
        diagnostic_translation_exists(message_chain, key, diagnostics)
    } else {
        has_row(i18n, language, key)
    }
}

fn diagnostic_translation_exists(chain: &[&MessageCatalog], key: &str, templates: &BTreeSet<String>) -> bool {
    let equation_template = equation_template_keys().contains(key);
    let dynamic_template = equation_template || (templates.contains(key) && key.contains('{') && !equation_message_keys().contains(key));
    let exact_only = matches!(
        key,
        "a linked (not embedded) picture was skipped"
            | "There's a problem with this formula:"
            | "XLSB module sheets were skipped."
            | "XLSB non-worksheet sheets were skipped."
            | "unsupported XLSB future-record and alternate-content blocks were skipped"
            | "Invalid XLSB merged ranges were skipped."
            | "a histogram, waterfall, treemap… chart without its chart part was skipped"
            | "grouped shapes are not supported and were skipped"
            | "an embedded object (diagram, OLE…) was skipped"
    );
    let lookup = |message: &str| {
        chain.iter().find_map(|catalog| {
            catalog.exact(message).or_else(|| {
                if exact_only {
                    return None;
                }
                catalog.template(message, &|_, capture, value| {
                    let translated = if !dynamic_template && matches!(capture, "token" | "expected" | "actual") {
                        chain.iter().find_map(|catalog| catalog.exact(value))
                    } else {
                        None
                    };
                    Some(translated.unwrap_or_else(|| value.to_owned()))
                })
            })
        })
    };
    if !dynamic_template {
        return lookup(key).is_some_and(|translation| translation != key);
    }
    let plain_equation_fallback =
        equation_template && chain.iter().find_map(|catalog| catalog.i18n.get(catalog.locale, "", key)).is_some_and(|translation| translation != key);
    let mut covered = |message: &str| lookup(message).map_or(plain_equation_fallback, |translation| translation != message);
    dynamic_template_translated(key, &mut covered)
        && chain
            .iter()
            .flat_map(|catalog| catalog.message_sources())
            .filter(|source| !source.contains('{'))
            .all(|source| !producer_exception(key, source) || covered(source))
}

const ALIGNEDAT: &str = "Too many math in a row: expected {expected}, but got {got}";
const FORMULA_LIMIT: &str = "formula is longer than {limit} characters";
const PREMISES: &str = "{command} needs {count} premise(s), but only {available} available";

fn producer_exception(template: &str, message: &str) -> bool {
    let Some(captures) = messages::unfill(template, message) else { return false };
    let number = |name| captures.iter().find(|(key, _)| *key == name).and_then(|(_, value)| value.parse::<u64>().ok());
    match template {
        FORMULA_LIMIT => number("limit") == Some(8_192),
        r"\@char with invalid code point {code}" => {
            number("code").and_then(|value| u32::try_from(value).ok()).is_some_and(|value| char::from_u32(value).is_none())
        }
        ALIGNEDAT => {
            matches!((number("expected"), number("got")), (Some(expected), Some(got)) if (1..=50).contains(&expected) && got > expected && got <= 1_250)
        }
        _ => false,
    }
}

// shortcut: probe sample counts, extend when a producer reveals an uncovered value.
fn dynamic_template_translated(template: &str, mut covered: impl FnMut(&str) -> bool) -> bool {
    if template == FORMULA_LIMIT {
        return covered("formula is longer than 8192 characters");
    }
    if template == PREMISES {
        // RaTeX's supported prooftree commands have arities 1..=5, including short aliases.
        for (arity, commands) in [
            (1, &[r"\UnaryInfC", r"\UnaryInf", r"\UIC"][..]),
            (2, &[r"\BinaryInfC", r"\BinaryInf", r"\BIC"][..]),
            (3, &[r"\TrinaryInfC", r"\TrinaryInf", r"\TIC"][..]),
            (4, &[r"\QuaternaryInfC", r"\QuaternaryInf"][..]),
            (5, &[r"\QuinaryInfC", r"\QuinaryInf"][..]),
        ] {
            for command in commands {
                for available in 0..arity {
                    if !covered(&format!("{command} needs {arity} premise(s), but only {available} available")) {
                        return false;
                    }
                }
            }
        }
        return true;
    }
    let (_, slots) = fill_template_with_sample(template, 'a', None);
    for (slot, name) in slots.iter().enumerate().filter(|(_, name)| takes_count(template, name)) {
        if template == r"\@char with invalid code point {code}" {
            // Surrogate, first out-of-range scalar, a producer fixture, and u32 maximum.
            for code in [55_296, 1_114_112, 268_435_455, u64::from(u32::MAX)] {
                if !covered(&fill_template_with_sample(template, 'a', Some((slot, code))).0) {
                    return false;
                }
            }
            continue;
        }
        let (start, end) = if template == ALIGNEDAT { if *name == "expected" { (1, 50) } else { (2, 1_250) } } else { (0, 1000) };
        for count in start..=end {
            if !covered(&fill_template_with_sample(template, 'a', Some((slot, count))).0) {
                return false;
            }
        }
    }
    slots.iter().any(|name| numeric_capture(template, name))
        || ['a', 'b'].into_iter().all(|probe| covered(&fill_template_with_sample(template, probe, None).0))
}

fn numeric_capture(template: &str, name: &str) -> bool {
    matches!(name, "n" | "count" | "available" | "limit" | "code") || (template == ALIGNEDAT && matches!(name, "expected" | "got"))
}

fn takes_count(template: &str, name: &str) -> bool {
    numeric_capture(template, name) || (template == "Invalid size: '{size}'" && name == "size")
}

fn fill_template_with_sample(template: &str, probe: char, numeric_slot: Option<(usize, u64)>) -> (String, Vec<&str>) {
    let mut filled = String::with_capacity(template.len());
    let mut values = BTreeMap::new();
    let mut slots = Vec::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        filled.push_str(before);
        match after.split_once('}').filter(|(name, _)| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'_')) {
            Some((name, tail)) => {
                let index = values.len();
                let sample = values.entry(name).or_insert_with(|| {
                    slots.push(name);
                    if let Some((_, value)) = numeric_slot.filter(|(slot, _)| *slot == index) {
                        value.to_string()
                    } else if let Some((_, count)) = numeric_slot.filter(|_| numeric_capture(template, name)) {
                        // This parser error requires got > expected. Include (1, 2).
                        if template == ALIGNEDAT && name == "expected" {
                            count.saturating_sub(1).min(1).to_string()
                        } else {
                            (1001 + index).to_string()
                        }
                    } else {
                        format!("__gridcraft_report_probe_{probe}_{index}__")
                    }
                });
                filled.push_str(sample);
                rest = tail;
            }
            None => {
                filled.push('{');
                rest = after;
            }
        }
    }
    filled.push_str(rest);
    (filled, slots)
}

fn diagnostic_template_keys() -> BTreeSet<String> {
    let templates = include_str!("../../crates/ui-egui/src/i18n/error_templates.rs")
        .split_once("const TEMPLATES: &[&str] = &[")
        .and_then(|(_, source)| source.split_once("];").map(|(templates, _)| templates));
    let mut keys: BTreeSet<String> = templates.map_or_else(BTreeSet::new, |source| literals(source).into_iter().map(|(key, _, _)| key).collect());
    keys.extend(equation_template_keys().iter().cloned());
    keys.extend(equation_message_keys().iter().cloned());
    keys.insert("unexpected end of formula".to_owned());
    keys.insert("Select a chart first.".to_owned());
    keys.insert("missing `area` (rows|columns|values|filters)".to_owned());
    keys.insert("The formula is empty.".to_owned());
    keys.insert("The workbook is protected and cannot be changed.".to_owned());
    keys.insert("a linked (not embedded) picture was skipped".to_owned());
    keys.insert("XLSB module sheets were skipped.".to_owned());
    keys.insert("XLSB non-worksheet sheets were skipped.".to_owned());
    keys.insert("unsupported XLSB future-record and alternate-content blocks were skipped".to_owned());
    keys.insert("Invalid XLSB merged ranges were skipped.".to_owned());
    keys.insert("There's a problem with this formula:".to_owned());
    keys.insert("a histogram, waterfall, treemap… chart without its chart part was skipped".to_owned());
    keys.insert("grouped shapes are not supported and were skipped".to_owned());
    keys.insert("an embedded object (diagram, OLE…) was skipped".to_owned());
    keys.extend(
        ["array rows must have the same length", "formula is nested too deeply", "invalid 3-D reference", "too many arguments"].map(str::to_owned),
    );
    keys
}

fn equation_template_keys() -> &'static BTreeSet<String> {
    static KEYS: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        include_str!("../../crates/ui-egui/src/equation.rs")
            .split_once("const RATEX_TEMPLATES: &[&str] = &[")
            .and_then(|(_, source)| source.split_once("];").map(|(templates, _)| templates))
            .into_iter()
            .flat_map(literals)
            .map(|(key, _, _)| key)
            .collect()
    })
}

fn equation_message_keys() -> &'static BTreeSet<String> {
    static KEYS: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        include_str!("../../crates/ui-egui/src/equation.rs")
            .split_once("const RATEX_MESSAGES: &[&str] = &[")
            .and_then(|(_, source)| source.split_once("];").map(|(messages, _)| messages))
            .into_iter()
            .flat_map(literals)
            .map(|(key, _, _)| key)
            .collect()
    })
}

/// Per language: how many reference keys it lacks, then the first [`LIST_CAP`] of them.
pub fn render(catalogs: &BTreeMap<String, BTreeSet<String>>, inventory: &BTreeSet<String>) -> String {
    let mut reference = inventory.clone();
    reference.extend(catalogs.values().flatten().cloned());
    let mut out =
        format!("i18n-report: {} interface strings across {} catalogs; a string a catalog lacks shows in English\n", reference.len(), catalogs.len());
    for (language, keys) in catalogs {
        let missing: Vec<&String> = reference.iter().filter(|key| !keys.contains(key.as_str())).collect();
        let _ = writeln!(out, "  {language}: {} missing", missing.len());
        list(&mut out, missing.iter().map(|key| key.as_str()), missing.len());
    }
    out
}

/// The explicit interface inventory, rather than a catalog implementation. It lets the report
/// include UI strings that already call `Language::tr` but do not have a translation yet.
fn inventory_keys(source: &str) -> Result<BTreeSet<String>, String> {
    let (_, source) = source.split_once("pub(super) const INTERFACE: &[&str] = &[").ok_or("INTERFACE initializer not recognized")?;
    let (source, _) = source.split_once("];").ok_or("INTERFACE initializer not terminated")?;
    Ok(literals(source).into_iter().map(|(value, _, _)| value).collect())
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
fn argument_help_legacy(catalogs: &BTreeMap<String, BTreeSet<String>>, keys: &BTreeSet<String>) -> String {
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
    for key in keys {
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
    use std::cell::Cell;

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new(tag: &str) -> Self {
            for attempt in 0..10_000 {
                let path = env::temp_dir().join(format!("gridcraft-i18n-{tag}-{}-{attempt}", std::process::id()));
                match std::fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("{}: {error}", path.display()),
                }
            }
            panic!("could not create a fresh i18n test directory")
        }
    }

    impl std::ops::Deref for TestRoot {
        type Target = PathBuf;

        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fixture(rows: &craft_i18n::Embedded) -> MessageCatalog {
        let [(code, common, app)] = rows else { panic!("expected a single locale") };
        let catalog = MessageCatalog::new(code, common, app).unwrap();
        assert!(catalog.i18n.check_all().is_empty(), "invalid fixture: {:?}", catalog.i18n.check_all());
        catalog
    }

    fn external_translation_exists_test(catalog: &MessageCatalog, key: &str, diagnostics: &BTreeSet<String>) -> bool {
        external_translation_exists_with_chain(&catalog.i18n, catalog.locale, key, diagnostics, &[catalog])
    }

    #[test]
    fn external_coverage_matches_runtime_lookup_channels_and_literal_pipes() {
        let catalogs: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "menu\tSave\tEnregistrer\n@msg\tmissing `area` (rows|columns|values|filters)\tZone manquante\n@msg\tmissing picture {target}\tImage absente {target}\n@msg\tunexpected {token}\tInattendu {token}\n",
        )];
        let i18n = fixture(catalogs);
        let fr = i18n.locale;
        let diagnostics = diagnostic_template_keys();
        assert!(diagnostics.contains("Double superscript"));
        assert!(diagnostics.contains("Expected URL"));
        assert_eq!(i18n.i18n.message_exact(fr, "missing `area` (rows|columns|values|filters)"), Some("Zone manquante".to_owned()));
        assert!(external_translation_exists_test(&i18n, "menu|Save", &diagnostics));
        assert!(external_translation_exists_test(&i18n, "missing `area` (rows|columns|values|filters)", &diagnostics));
        assert!(!external_translation_exists_test(&i18n, "missing picture {target}", &diagnostics));
        assert!(external_translation_exists_test(&i18n, "unexpected end of formula", &diagnostics));

        let plain_templates: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "\tbad number `{number}`\tNombre erroné `{number}`\n\tUI format {name}\tFormat {name}\n\tSelect a chart first.\tSélectionnez un graphique.\n",
        )];
        let plain_i18n = fixture(plain_templates);
        assert!(!external_translation_exists_test(&plain_i18n, "bad number `{number}`", &diagnostics));
        assert!(external_translation_exists_test(&plain_i18n, "UI format {name}", &diagnostics));
        assert!(external_translation_exists_test(&plain_i18n, "Select a chart first.", &diagnostics));

        let message_only_ui_template: &craft_i18n::Embedded = &[("fr", "", "@msg\tUI format {name}\tFormat {name}\n")];
        let message_only_i18n = fixture(message_only_ui_template);
        assert!(!external_translation_exists_test(&message_only_i18n, "UI format {name}", &diagnostics));

        let message_templates: &craft_i18n::Embedded = &[("fr", "", "@msg\tbad number `{number}`\tNombre erroné `{number}`\n")];
        let message_i18n = fixture(message_templates);
        assert!(external_translation_exists_test(&message_i18n, "bad number `{number}`", &diagnostics));

        let identity_template: &craft_i18n::Embedded = &[("fr", "", "@msg\tbad number `{number}`\tbad number `{number}`\n")];
        let identity_i18n = fixture(identity_template);
        assert!(!external_translation_exists_test(&identity_i18n, "bad number `{number}`", &diagnostics));

        let plain_catalog: &craft_i18n::Embedded = &[("fr", "", "\tmissing `area` (rows|columns|values|filters)\tZone simple\n")];
        let plain_i18n = fixture(plain_catalog);
        assert!(external_translation_exists_test(&plain_i18n, "missing `area` (rows|columns|values|filters)", &diagnostics));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn the_argument_help_is_inventoried_without_any_catalog_row() {
        let sum = gridcraft_engine::functions::params::describe("SUM", "number").unwrap();
        assert!(argument_help_keys().contains(sum));
        let n = argument_help_keys().len();
        let keys = argument_help_keys();
        let report =
            argument_help_legacy(&BTreeMap::from([("de".to_owned(), BTreeSet::new()), ("es".to_owned(), BTreeSet::from([sum.to_owned()]))]), &keys);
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

        let report = render(&BTreeMap::from([("de".to_owned(), de), ("ja".to_owned(), ja)]), &BTreeSet::new());
        assert!(report.starts_with("i18n-report: 3 interface strings across 2 catalogs"), "{report}");
        assert!(report.contains("  de: 1 missing\n      \"Long …\"\n"), "{report}");
        assert!(report.contains("  ja: 1 missing\n      \"Line\\nbreak \\\"quoted\\\"\"\n"), "{report}");
    }

    #[test]
    fn report_counts_inventory_keys_even_when_no_catalog_has_them() {
        let report = render(&BTreeMap::from([("de".to_owned(), BTreeSet::from(["Translated".to_owned()]))]), &BTreeSet::from(["UI only".to_owned()]));
        assert!(report.starts_with("i18n-report: 2 interface strings across 1 catalogs"), "{report}");
        assert!(report.contains("  de: 1 missing\n      \"UI only\"\n"), "{report}");
    }

    #[test]
    fn inventory_keys_reads_the_explicit_interface_list() {
        let source = r#"
pub(super) const INTERFACE: &[&str] = &[
    "Paste",
    "Long \u{2026}",
];
"#;
        assert_eq!(inventory_keys(source).unwrap().iter().map(String::as_str).collect::<Vec<_>>(), ["Long …", "Paste"]);
        assert_eq!(inventory_keys(&format!("{source}\nconst OTHER: &[&str] = &[\"Not an interface key\"];\n")).unwrap().len(), 2);
        assert!(inventory_keys("pub(super) const INTERFACE: &[&str] = something_else;").is_err());
    }

    #[test]
    fn craft_catalog_report_checks_context_and_plain_rows() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("fr", "", "\tOpen\tOuvrir\nmenu\tSave\tEnregistrer\n@msg\tSave\tSauver message\n\tBad {name}\tMauvais {name}\n")];
        let i18n = fixture(CATALOGS);
        let single = fixture(CATALOGS);
        let message_catalogs = vec![single];
        let inventory = BTreeSet::from(["Open".into(), "dialog|Save".into(), "menu|Save".into(), "Bad {name}".into(), "Missing".into()]);
        let argument_help = BTreeSet::from(["Open".into(), "Save".into(), "Bad {name}".into(), "Missing help".into()]);
        let report = render_external(&i18n.i18n, &["fr".into()], &message_catalogs, &inventory, &argument_help);
        assert!(report.starts_with("i18n-report: 5 GridCraft interface strings across 1 craft-i18n catalogs"), "{report}");
        assert!(report.contains("missing external catalog coverage; the UI may use the Rust fallback"), "{report}");
        assert!(report.contains("  fr: 2 missing\n      \"Missing\"\n      \"dialog|Save\"\n"), "{report}");
        assert!(report.contains("function argument help: 4 English keys"), "{report}");
        assert!(report.contains("    fr: 2 missing\n      \"Missing help\"\n      \"Save\"\n"), "{report}");
    }

    #[test]
    fn regional_identity_message_template_shadows_parent_exact_message_in_report() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tunexpected {token}\tunexpected {token}\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tunexpected A\tInesperado A\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let chain = [&regional, &parent];
        assert!(!diagnostic_translation_exists(&chain, "unexpected A", &diagnostic_template_keys()));
    }

    #[test]
    fn captured_message_rows_are_counted_like_runtime_translations() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tunexpected {token}\tunexpected {token}\n@msg\tend of formula\tfin de la formule\n")];
        let i18n = fixture(CATALOGS);
        let chain = [&i18n];
        assert!(diagnostic_translation_exists(&chain, "unexpected end of formula", &diagnostic_template_keys()));
    }

    #[test]
    fn counted_message_rows_match_numeric_capture_aliases_in_report() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msgplural\tprooftree ended with {n} proof stack item(s), expected 1|prooftree ended with {n} proof stack item(s), expected 1\t{n} élément de pile|{n} éléments de pile\n",
        )];
        let i18n = fixture(CATALOGS);
        let key = "prooftree ended with {count} proof stack item(s), expected 1";
        assert!(diagnostic_translation_exists(&[&i18n], key, &BTreeSet::from([key.to_owned()])));
    }

    #[test]
    fn counted_rows_do_not_cover_text_captures() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msgplural\tUndefined control sequence: {n}|Undefined control sequence: {n}\tSéquence inconnue : {n}|Séquence inconnue : {n}\n",
        )];
        let i18n = fixture(CATALOGS);
        let fr = i18n.locale;
        let template = "Undefined control sequence: {name}";
        assert_eq!(i18n.i18n.message(fr, "Undefined control sequence: \\foo"), "Undefined control sequence: \\foo");
        assert!(!diagnostic_translation_exists(&[&i18n], template, &BTreeSet::from([template.to_owned()])));
    }

    #[test]
    fn counted_coverage_checks_every_numeric_capture_slot() {
        let template = "Too many math in a row: expected {expected}, but got {got}";
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tToo many math in a row: expected 1, but got 2\tToo many math in a row: expected 1, but got 2\n@msg\tToo many math in a row: expected {expected}, but got {got}\tTrop de formules : attendu {expected}, obtenu {got}\n",
        )];
        let i18n = fixture(CATALOGS);
        assert!(!diagnostic_translation_exists(&[&i18n], template, &BTreeSet::from([template.to_owned()])));
    }

    #[test]
    fn known_template_match_includes_counted_identity_rows() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("pt-br", "", "@msgplural\tInvalid size: '{n}'|Invalid sizes: '{n}'\tInvalid size: '{n}'|Invalid size: '{n}'\n")];
        let i18n = fixture(CATALOGS);
        let templates = BTreeSet::from(["Invalid size: '{size}'".to_owned()]);
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tInvalid size: '{size}'\tTamanho inválido: '{size}'\n")];
        let parent = fixture(PARENT);
        let chain = [&i18n, &parent];
        assert!(!diagnostic_translation_exists(&chain, "Invalid size: '{size}'", &templates));
        assert_eq!(i18n.template("Invalid size: '3'", &|_, _, value| Some(value.to_owned())).as_deref(), Some("Invalid size: '3'"));
    }

    #[test]
    fn coverage_checks_the_alignedat_error_emitted_by_ratex() {
        let key = "Too many math in a row: expected {expected}, but got {got}";
        let message = "Too many math in a row: expected 1, but got 2";
        #[cfg(feature = "engine")]
        assert_eq!(gridcraft_engine::math::layout(r"\begin{alignedat}{1}a&b&c&d\end{alignedat}").err().unwrap().message, message);
        static REGIONAL: &craft_i18n::Embedded = &[(
            "pt-br",
            "",
            "@msg\tToo many math in a row: expected 1, but got 2\tToo many math in a row: expected 1, but got 2\n@msg\tToo many math in a row: expected {expected}, but got {got}\tEsperado {expected}; encontrado {got}\n",
        )];
        let i18n = fixture(REGIONAL);
        let locale = i18n.locale;
        assert_eq!(i18n.i18n.message(locale, message), message);
        assert!(!diagnostic_translation_exists(&[&i18n], key, &diagnostic_template_keys()));
    }

    #[test]
    fn invalid_code_point_coverage_samples_an_error_ratex_emits() {
        let key = r"\@char with invalid code point {code}";
        assert!(equation_template_keys().contains(key));
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\t\\\\@char with invalid code point 268435455\t\\\\@char with invalid code point 268435455\n@msg\t\\\\@char with invalid code point {code}\tPoint invalide {code}\n",
        )];
        let catalog = fixture(CATALOGS);
        assert!(!diagnostic_translation_exists(&[&catalog], key, &diagnostic_template_keys()));
    }

    #[test]
    fn each_size_probe_can_use_its_own_catalog() {
        static REGIONAL: &craft_i18n::Embedded =
            &[("pt-br", "", "@msgplural\tInvalid size: '{n}'|Invalid size: '{n}'\tTamanho regional: '{n}'|Tamanho regional: '{n}'\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tInvalid size: '{size}'\tTamanho inválido: '{size}'\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let chain = [&regional, &parent];
        assert!(diagnostic_translation_exists(&chain, "Invalid size: '{size}'", &diagnostic_template_keys()));
    }

    #[test]
    fn quoted_identity_with_a_backslash_blocks_parent_coverage() {
        static REGIONAL: &craft_i18n::Embedded = &[(
            "pt-br",
            "",
            "@msg\tGot function '{function}' with no arguments as \\\\tag\tGot function '{function}' with no arguments as \\\\tag\n",
        )];
        static PARENT: &craft_i18n::Embedded =
            &[("pt", "", "@msg\tGot function '{function}' with no arguments as \\\\tag\tFunção '{function}' sem argumento em \\\\tag\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let chain = [&regional, &parent];
        assert!(!diagnostic_translation_exists(&chain, r"Got function '{function}' with no arguments as \tag", &diagnostic_template_keys()));
    }

    #[test]
    fn translated_quoted_text_does_not_hide_identity_for_counts() {
        static REGIONAL: &craft_i18n::Embedded = &[(
            "pt-br",
            "",
            "@msgplural\tInvalid size: '{n}'|Invalid size: '{n}'\tInvalid size: '{n}'|Invalid size: '{n}'\n@msg\tInvalid size: '{size}'\tTamanho inválido: '{size}'\n",
        )];
        let i18n = fixture(REGIONAL);
        let locale = i18n.locale;
        let key = "Invalid size: '{size}'";
        assert_ne!(i18n.i18n.message(locale, "Invalid size: 'abc'"), "Invalid size: 'abc'");
        assert_eq!(i18n.i18n.message(locale, "Invalid size: '3'"), "Invalid size: '3'");
        assert!(!diagnostic_translation_exists(&[&i18n], key, &BTreeSet::from([key.to_owned()])));
    }

    #[test]
    fn translated_text_probe_does_not_hide_identity_counted_template() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msgplural\tExpected {n} item(s)|Expected {n} item(s)\tExpected {n} item(s)|Expected {n} item(s)\n@msg\tExpected {count} item(s)\tCompteur {count} item(s)\n",
        )];
        let i18n = fixture(CATALOGS);
        let fr = i18n.locale;
        assert_eq!(i18n.i18n.message(fr, "Expected 2 item(s)"), "Expected 2 item(s)");
        assert_eq!(i18n.i18n.message(fr, "Expected __gridcraft_report_probe_a_0__ item(s)"), "Compteur __gridcraft_report_probe_a_0__ item(s)");
        assert!(!dynamic_template_translated("Expected {count} item(s)", |message| i18n.i18n.message(fr, message) != message));
    }

    #[test]
    fn counted_message_rows_do_not_cover_possibly_textual_quoted_captures() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("fr", "", "@msgplural\tInvalid size: '{n}'|Invalid size: '{n}'\tTaille invalide : '{n}'|Taille invalide : '{n}'\n")];
        let i18n = fixture(CATALOGS);
        let key = "Invalid size: '{size}'";
        assert!(!diagnostic_translation_exists(&[&i18n], key, &BTreeSet::from([key.to_owned()])));
    }

    #[test]
    fn quoted_regional_identity_template_shadows_parent_translation() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tno sheet named `{sheet}`\tno sheet named `{sheet}`\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tno sheet named `{sheet}`\tPlanilha não encontrada: `{sheet}`\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let chain = [&regional, &parent];
        assert!(!diagnostic_translation_exists(&chain, "no sheet named `{sheet}`", &diagnostic_template_keys()));
        assert!(!diagnostic_translation_exists(&chain, "no sheet named `Sheet1`", &diagnostic_template_keys()));
    }

    #[test]
    fn exact_message_rows_for_ui_errors_are_counted_as_translations() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "@msg\tSelect a chart first.\tSélectionnez un graphique.\n")];
        let i18n = fixture(CATALOGS);
        let fr = i18n.locale;
        assert_eq!(i18n.i18n.message_exact(fr, "Select a chart first."), Some("Sélectionnez un graphique.".into()));
        assert!(external_translation_exists_test(&i18n, "Select a chart first.", &diagnostic_template_keys()));
    }

    #[test]
    fn import_warning_coverage_requires_an_exact_row() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "@msg\ta linked {rest}\tImage liée {rest}\n")];
        let i18n = fixture(CATALOGS);
        let fr = i18n.locale;
        let warning = "a linked (not embedded) picture was skipped";
        assert_eq!(i18n.i18n.message(fr, warning), "Image liée (not embedded) picture was skipped");
        assert!(!external_translation_exists_test(&i18n, warning, &diagnostic_template_keys()));
    }

    #[test]
    fn import_warning_coverage_falls_back_to_parent_catalogs() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "")];
        static PARENT: &craft_i18n::Embedded =
            &[("pt", "", "@msg\ta linked (not embedded) picture was skipped\tUma imagem vinculada foi ignorada\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let chain = [&regional, &parent];
        let warning = "a linked (not embedded) picture was skipped";
        assert!(diagnostic_translation_exists(&chain, warning, &diagnostic_template_keys()));
    }

    #[test]
    fn exact_message_rows_for_equation_errors_are_counted_as_translations() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "@msg\tDouble superscript\tExposant double\n@msg\tExpected URL\tURL attendu\n")];
        let i18n = fixture(CATALOGS);
        assert!(external_translation_exists_test(&i18n, "Double superscript", &diagnostic_template_keys()));
        assert!(external_translation_exists_test(&i18n, "Expected URL", &diagnostic_template_keys()));
    }

    #[test]
    fn exact_message_rows_for_formula_and_import_warnings_are_counted() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tThe formula is empty.\tLa formule est vide.\n@msg\tThe workbook is protected and cannot be changed.\tLe classeur est protégé et ne peut pas être modifié.\n@msg\ta linked (not embedded) picture was skipped\tUne image liée a été ignorée.\n@msg\tXLSB module sheets were skipped.\tLes feuilles de module XLSB ont été ignorées.\n@msg\tXLSB non-worksheet sheets were skipped.\tLes feuilles XLSB non-worksheet ont été ignorées.\n@msg\tInvalid XLSB merged ranges were skipped.\tLes plages fusionnées XLSB invalides ont été ignorées.\n@msg\tThere's a problem with this formula:\tProblème dans la formule :\n@msg\tarray rows must have the same length\tLes lignes du tableau doivent avoir la même longueur\n@msg\tformula is nested too deeply\tLa formule est trop imbriquée\n@msg\tinvalid 3-D reference\tRéférence 3D invalide\n@msg\ttoo many arguments\tTrop d'arguments\n",
        )];
        let i18n = fixture(CATALOGS);
        let diagnostics = diagnostic_template_keys();
        assert!(external_translation_exists_test(&i18n, "The formula is empty.", &diagnostics));
        assert!(diagnostics.contains("The workbook is protected and cannot be changed."));
        assert!(external_translation_exists_test(&i18n, "The workbook is protected and cannot be changed.", &diagnostics));
        assert!(external_translation_exists_test(&i18n, "a linked (not embedded) picture was skipped", &diagnostics));
        assert!(diagnostics.contains("XLSB module sheets were skipped."));
        assert!(external_translation_exists_test(&i18n, "XLSB module sheets were skipped.", &diagnostics));
        assert!(diagnostics.contains("XLSB non-worksheet sheets were skipped."));
        assert!(external_translation_exists_test(&i18n, "XLSB non-worksheet sheets were skipped.", &diagnostics));
        assert!(diagnostics.contains("Invalid XLSB merged ranges were skipped."));
        assert!(external_translation_exists_test(&i18n, "Invalid XLSB merged ranges were skipped.", &diagnostics));
        assert!(external_translation_exists_test(&i18n, "There's a problem with this formula:", &diagnostics));
        for key in ["array rows must have the same length", "formula is nested too deeply", "invalid 3-D reference", "too many arguments"] {
            assert!(diagnostics.contains(key), "{key} is missing from diagnostic inventory");
            assert!(external_translation_exists_test(&i18n, key, &diagnostics), "{key}");
        }
    }

    #[test]
    fn formula_wrapper_prefix_requires_an_exact_catalog_row() {
        let key = "There's a problem with this formula:";
        static BROAD: &craft_i18n::Embedded = &[("fr", "", "@msg\tThere's a problem with {subject}:\tProblème avec {subject} :\n")];
        let catalog = fixture(BROAD);
        assert!(!diagnostic_translation_exists(&[&catalog], key, &diagnostic_template_keys()));
        static EXACT: &craft_i18n::Embedded = &[("fr", "", "@msg\tThere's a problem with this formula:\tProblème dans la formule :\n")];
        let catalog = fixture(EXACT);
        assert!(diagnostic_translation_exists(&[&catalog], key, &diagnostic_template_keys()));
    }

    #[test]
    fn exact_message_row_for_xlsb_record_warning_is_counted() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tunsupported XLSB future-record and alternate-content blocks were skipped\tLes blocs XLSB non pris en charge ont été ignorés\n",
        )];
        let i18n = fixture(CATALOGS);
        let key = "unsupported XLSB future-record and alternate-content blocks were skipped";
        let diagnostics = diagnostic_template_keys();
        assert!(diagnostics.contains(key));
        assert!(external_translation_exists_test(&i18n, key, &diagnostics));
    }

    #[test]
    fn exact_message_rows_for_fixed_drawing_warnings_are_counted() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\ta histogram, waterfall, treemap… chart without its chart part was skipped\tGraphique ignoré\n@msg\tgrouped shapes are not supported and were skipped\tFormes groupées ignorées\n@msg\tan embedded object (diagram, OLE…) was skipped\tObjet incorporé ignoré\n",
        )];
        let i18n = fixture(CATALOGS);
        let diagnostics = diagnostic_template_keys();
        for key in [
            "a histogram, waterfall, treemap… chart without its chart part was skipped",
            "grouped shapes are not supported and were skipped",
            "an embedded object (diagram, OLE…) was skipped",
        ] {
            assert!(diagnostics.contains(key), "{key} missing from diagnostic inventory");
            assert!(external_translation_exists_test(&i18n, key, &diagnostics), "{key}");
        }
    }

    #[test]
    fn fixed_equation_message_with_braces_uses_plain_lookup() {
        let key = "{subarray} can contain only one column";
        static PLAIN: &craft_i18n::Embedded = &[("fr", "", "\t{subarray} can contain only one column\t{subarray} ne peut contenir qu'une colonne\n")];
        let i18n = fixture(PLAIN);
        assert!(external_translation_exists_test(&i18n, key, &diagnostic_template_keys()));
    }

    #[test]
    fn equation_template_rows_match_runtime_lookup() {
        let template = "Invalid color: '{color}'";
        assert!(diagnostic_template_keys().contains(template));

        static MESSAGE: &craft_i18n::Embedded = &[("fr", "", "@msg\tInvalid color: '{color}'\tCouleur invalide : '{color}'\n")];
        let i18n = fixture(MESSAGE);
        assert!(external_translation_exists_test(&i18n, template, &diagnostic_template_keys()));

        static PLAIN: &craft_i18n::Embedded = &[("fr", "", "\tInvalid color: '{color}'\tCouleur invalide : '{color}'\n")];
        let i18n = fixture(PLAIN);
        assert!(external_translation_exists_test(&i18n, template, &diagnostic_template_keys()));
    }

    #[test]
    fn equation_template_coverage_requires_a_runtime_shaped_message() {
        let template = "Undefined control sequence: {name}";
        static LITERAL: &craft_i18n::Embedded = &[("fr", "", "@msg\tUndefined control sequence: {{name}}\tSéquence inconnue : {{name}}\n")];
        let i18n = fixture(LITERAL);
        assert!(!external_translation_exists_test(&i18n, template, &diagnostic_template_keys()));

        static MESSAGE: &craft_i18n::Embedded = &[("fr", "", "@msg\tUndefined control sequence: {name}\tSéquence inconnue : {name}\n")];
        let i18n = fixture(MESSAGE);
        assert!(external_translation_exists_test(&i18n, template, &diagnostic_template_keys()));

        static RENAMED_CAPTURE: &craft_i18n::Embedded = &[("fr", "", "@msg\tUndefined control sequence: {other}\tSéquence inconnue : {other}\n")];
        let i18n = fixture(RENAMED_CAPTURE);
        assert!(external_translation_exists_test(&i18n, template, &diagnostic_template_keys()));

        let repeated_template = "Too many math in a row: expected {expected}, but got {got}";
        static REPEATED_CAPTURE: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tToo many math in a row: expected {x}, but got {x}\tTrop de mathématiques : {x}, {x}\n")];
        let i18n = fixture(REPEATED_CAPTURE);
        assert!(i18n.template("Too many math in a row: expected 1, but got 1", &|_, _, value| Some(value.to_owned())).is_some());
        assert!(!external_translation_exists_test(&i18n, repeated_template, &diagnostic_template_keys()));

        static DISTINCT_CAPTURE: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tToo many math in a row: expected {expected}, but got {got}\tTrop de mathématiques : attendu {expected}, reçu {got}\n",
        )];
        let i18n = fixture(DISTINCT_CAPTURE);
        assert!(external_translation_exists_test(&i18n, repeated_template, &diagnostic_template_keys()));

        static FIXED: &craft_i18n::Embedded = &[("fr", "", "@msg\tUndefined control sequence: sample\tSéquence inconnue : sample\n")];
        let i18n = fixture(FIXED);
        assert!(!external_translation_exists_test(&i18n, template, &diagnostic_template_keys()));

        static IDENTITY_WITH_CAPTURE_TRANSLATION: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tUndefined control sequence: {name}\tUndefined control sequence: {name}\n\tsample\téchantillon\n")];
        let i18n = fixture(IDENTITY_WITH_CAPTURE_TRANSLATION);
        assert!(!external_translation_exists_test(&i18n, template, &diagnostic_template_keys()));
    }

    #[test]
    fn equation_template_coverage_handles_backslashes_in_template_text() {
        let template = r"Got function '{function}' with no arguments as \tag";
        assert!(equation_template_keys().contains(template));
        static CATALOG: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tGot function '{function}' with no arguments as \\\\tag\tFonction '{function}' sans argument en \\\\tag\n")];
        let i18n = fixture(CATALOG);
        assert!(external_translation_exists_test(&i18n, template, &diagnostic_template_keys()));
    }

    #[test]
    fn dynamic_engine_template_coverage_uses_filled_messages() {
        let template = "no sheet named `{sheet}`";
        assert!(diagnostic_template_keys().contains(template));

        static LITERAL: &craft_i18n::Embedded = &[("fr", "", "@msg\tno sheet named `{{sheet}}`\tAucune feuille littérale `{{sheet}}`\n")];
        let i18n = fixture(LITERAL);
        assert!(i18n.template("no sheet named `{sheet}`", &|_, _, value| Some(value.to_owned())).is_some());
        assert!(!external_translation_exists_test(&i18n, template, &diagnostic_template_keys()));

        static MESSAGE: &craft_i18n::Embedded = &[("fr", "", "@msg\tno sheet named `{name}`\tFeuille inconnue : `{name}`\n")];
        let i18n = fixture(MESSAGE);
        assert!(external_translation_exists_test(&i18n, template, &diagnostic_template_keys()));
    }

    #[test]
    fn escaped_regional_identity_is_not_a_match_for_captured_equation_names() {
        static REGIONAL: &craft_i18n::Embedded = &[(
            "pt-br",
            "",
            "@msg\tMismatch: \\\\begin{{begin}} matched by \\\\end{{end}}\tMismatch: \\\\begin{{begin}} matched by \\\\end{{end}}\n",
        )];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tMismatch: {before} matched by {after}\tNão corresponde: {before} e {after}\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let chain = [&regional, &parent];
        let key = r"Mismatch: \begin{{begin}} matched by \end{{end}}";
        assert!(diagnostic_translation_exists(&chain, key, &diagnostic_template_keys()));
    }

    #[test]
    fn quoted_equation_identity_template_shadows_parent_translation() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tInvalid color: '{color}'\tInvalid color: '{color}'\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tInvalid color: '{color}'\tCor inválida: '{color}'\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let regional_locale = regional.locale;
        let parent_locale = parent.locale;
        let message = "Invalid color: 'zz!'";
        let capture_seen = Cell::new(false);
        assert_eq!(
            regional.i18n.message_with(regional_locale, message, &|_, _, _| {
                capture_seen.set(true);
                None
            }),
            message
        );
        assert!(!capture_seen.get());
        assert_eq!(parent.i18n.message_with(parent_locale, message, &|_, _, _| None), "Cor inválida: 'zz!'");
        let regional_only = [&regional];
        assert!(!diagnostic_translation_exists(&regional_only, "Invalid color: '{color}'", &diagnostic_template_keys()));
        let chain = [&regional, &parent];

        assert!(!diagnostic_translation_exists(&chain, "Invalid color: '{color}'", &diagnostic_template_keys()));
    }

    #[test]
    fn regional_identity_equation_template_stops_fallback() {
        let template = "Undefined control sequence: {name}";
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tUndefined control sequence: {name}\tUndefined control sequence: {name}\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tUndefined control sequence: {name}\tSequência de controle indefinida: {name}\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let chain = [&regional, &parent];
        assert!(!diagnostic_translation_exists(&chain, template, &diagnostic_template_keys()));
    }

    #[test]
    fn parent_equation_message_precedes_regional_plain_template_fallback() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "\tInvalid color: '{color}'\tInvalid color: '{color}'\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tInvalid color: '{color}'\tCor inválida: '{color}'\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let chain = [&regional, &parent];

        assert!(diagnostic_translation_exists(&chain, "Invalid color: '{color}'", &diagnostic_template_keys()));
    }

    #[test]
    fn regional_identity_missing_area_row_is_not_reported_as_translated() {
        let key = "missing `area` (rows|columns|values|filters)";
        static REGIONAL: &craft_i18n::Embedded =
            &[("pt-br", "", "@msg\tmissing `area` (rows|columns|values|filters)\tmissing `area` (rows|columns|values|filters)\n")];
        static PARENT_PLAIN: &craft_i18n::Embedded = &[("pt", "", "\tmissing `area` (rows|columns|values|filters)\tÁrea ausente\n")];
        static REGIONAL_PLAIN: &craft_i18n::Embedded =
            &[("pt-br", "", "\tmissing `area` (rows|columns|values|filters)\tmissing `area` (rows|columns|values|filters)\n")];
        static PARENT_MESSAGE: &craft_i18n::Embedded = &[("pt", "", "@msg\tmissing `area` (rows|columns|values|filters)\tÁrea ausente\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT_PLAIN);
        let regional_locale = regional.locale;
        let chain = [&regional, &parent];

        assert!(!external_translation_exists_with_chain(&regional.i18n, regional_locale, key, &diagnostic_template_keys(), &chain));

        let regional_plain = fixture(REGIONAL_PLAIN);
        let parent_message = fixture(PARENT_MESSAGE);
        let regional_locale = regional_plain.locale;
        let chain = [&regional_plain, &parent_message];
        assert!(!external_translation_exists_with_chain(&regional_plain.i18n, regional_locale, key, &diagnostic_template_keys(), &chain));
    }

    #[test]
    fn regional_pivot_message_template_precedes_parent_identity_row() {
        let key = "missing `area` (rows|columns|values|filters)";
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tmissing {parameter}\tFalta {parameter}\n")];
        static PARENT: &craft_i18n::Embedded =
            &[("pt", "", "@msg\tmissing `area` (rows|columns|values|filters)\tmissing `area` (rows|columns|values|filters)\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let regional_locale = regional.locale;
        let chain = [&regional, &parent];

        assert!(external_translation_exists_with_chain(&regional.i18n, regional_locale, key, &diagnostic_template_keys(), &chain));
    }

    #[test]
    fn regional_identity_pivot_message_blocks_parent_template_fallback() {
        let key = "missing `area` (rows|columns|values|filters)";
        static REGIONAL: &craft_i18n::Embedded =
            &[("pt-br", "", "@msg\tmissing `area` (rows|columns|values|filters)\tmissing `area` (rows|columns|values|filters)\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tmissing {parameter}\tFalta {parameter}\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let regional_locale = regional.locale;
        let chain = [&regional, &parent];

        assert!(!external_translation_exists_with_chain(&regional.i18n, regional_locale, key, &diagnostic_template_keys(), &chain));
    }

    #[test]
    fn plain_rows_do_not_cover_dynamic_diagnostic_templates() {
        static PLAIN: &craft_i18n::Embedded = &[("fr", "", "\tno sheet named `{sheet}`\tFeuille introuvable `{sheet}`\n")];
        let i18n = fixture(PLAIN);
        assert_eq!(i18n.exact("no sheet named `{sheet}`").as_deref(), Some("Feuille introuvable `{sheet}`"));
        assert!(!external_translation_exists_test(&i18n, "no sheet named `{sheet}`", &diagnostic_template_keys()));

        static MESSAGE: &craft_i18n::Embedded = &[("fr", "", "@msg\tno sheet named `{sheet}`\tFeuille introuvable : `{sheet}`\n")];
        let i18n = fixture(MESSAGE);
        assert!(external_translation_exists_test(&i18n, "no sheet named `{sheet}`", &diagnostic_template_keys()));
    }

    #[test]
    fn regional_identity_template_with_different_capture_blocks_parent_exact_translation() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tunexpected {other}\tunexpected {other}\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tunexpected end of formula\tFim inesperado\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let chain = [&regional, &parent];
        assert!(!diagnostic_translation_exists(&chain, "unexpected end of formula", &diagnostic_template_keys()));
    }

    #[test]
    fn any_known_regional_identity_template_blocks_parent_fallback() {
        static REGIONAL: &craft_i18n::Embedded =
            &[("pt-br", "", "@msg\tunexpected {other}\tunexpected {other}\n@msg\tunexpected {token}\tunexpected {token}\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tunexpected end of formula\tFim inesperado\n")];
        let regional = fixture(REGIONAL);
        let parent = fixture(PARENT);
        let chain = [&regional, &parent];
        assert!(!diagnostic_translation_exists(&chain, "unexpected end of formula", &diagnostic_template_keys()));
    }

    #[test]
    fn selected_safe_external_template_is_covered_by_the_report() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tinvalid cell reference `{cell}` for `{key}`\tRéférence `{cell}` invalide pour `{key}`\n@msg\tinvalid cell reference `x` for `y` for `{key}`\tRéférence spéciale pour `{key}`\n",
        )];
        let catalog = fixture(CATALOGS);
        let message = "invalid cell reference `x` for `y` for `destination`";
        assert_eq!(catalog.template(message, &|_, _, value| Some(value.to_owned())).as_deref(), Some("Référence spéciale pour `destination`"));
        assert_eq!(catalog.template("invalid cell reference `a` for `b` for `destination`", &|_, _, value| Some(value.to_owned())), None);
        let key = "invalid cell reference `{cell}` for `{key}`";
        assert!(diagnostic_translation_exists(&[&catalog], key, &diagnostic_template_keys()));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn formula_length_coverage_uses_the_producer_limit() {
        let limit = gridcraft_engine::formula::MAX_FORMULA_LEN;
        assert_eq!(limit, 8_192);
        let message = gridcraft_engine::formula::parse(&"x".repeat(limit + 1)).unwrap_err().msg;
        assert_eq!(message, format!("formula is longer than {limit} characters"));
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "@msg\tformula is longer than 8192 characters\tFormule trop longue\n")];
        let catalog = fixture(CATALOGS);
        assert_eq!(catalog.exact(&message).as_deref(), Some("Formule trop longue"));
        assert!(diagnostic_translation_exists(&[&catalog], FORMULA_LIMIT, &diagnostic_template_keys()));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn producer_numeric_exceptions_block_coverage() {
        let aligned = format!("\\begin{{alignedat}}{{1}}a{}\\end{{alignedat}}", "&".repeat(2001));
        let aligned_message = gridcraft_engine::math::layout(&aligned).unwrap_err().message;
        assert_eq!(aligned_message, "Too many math in a row: expected 1, but got 1001");
        static ALIGNED: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tToo many math in a row: expected 1, but got 1001\tToo many math in a row: expected 1, but got 1001\n@msg\tToo many math in a row: expected {expected}, but got {got}\tTrop de maths : {expected}, {got}\n",
        )];
        let aligned_catalog = fixture(ALIGNED);
        assert!(!diagnostic_translation_exists(&[&aligned_catalog], ALIGNEDAT, &diagnostic_template_keys()));

        for (input, value) in [("\\char\"D800", 55_296), ("\\char\"110000", 1_114_112), ("\\char\"110001", 1_114_113)] {
            assert_eq!(gridcraft_engine::math::layout(input).unwrap_err().message, format!("\\@char with invalid code point {value}"));
        }
        static CODEPOINT: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\t\\\\@char with invalid code point 1114113\t\\\\@char with invalid code point 1114113\n@msg\t\\\\@char with invalid code point {code}\tPoint invalide {code}\n",
        )];
        let codepoint_catalog = fixture(CODEPOINT);
        assert!(!diagnostic_translation_exists(&[&codepoint_catalog], r"\@char with invalid code point {code}", &diagnostic_template_keys()));

        static PLAIN_EXACT: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "\tToo many math in a row: expected 1, but got 1001\tToo many math in a row: expected 1, but got 1001\n@msg\tToo many math in a row: expected {expected}, but got {got}\tTrop de maths : {expected}, {got}\n",
        )];
        let plain_catalog = fixture(PLAIN_EXACT);
        assert_eq!(plain_catalog.exact(&aligned_message).as_deref(), Some(aligned_message.as_str()));
        assert!(!diagnostic_translation_exists(&[&plain_catalog], ALIGNEDAT, &diagnostic_template_keys()));

        static PLURAL_EXACT: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msgplural\t\\\\@char with invalid code point 1114113|\\\\@char with invalid code point 1114114\t\\\\@char with invalid code point 1114113|\\\\@char with invalid code point 1114113\n@msg\t\\\\@char with invalid code point {code}\tPoint invalide {code}\n",
        )];
        let plural_catalog = fixture(PLURAL_EXACT);
        let codepoint_message = r"\@char with invalid code point 1114113";
        assert_eq!(plural_catalog.template(codepoint_message, &|_, _, value| Some(value.to_owned())).as_deref(), Some(codepoint_message));
        assert!(!diagnostic_translation_exists(&[&plural_catalog], r"\@char with invalid code point {code}", &diagnostic_template_keys()));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn premise_coverage_uses_real_commands_and_related_counts() {
        let actual = gridcraft_engine::math::layout(r"\begin{prooftree}\BinaryInfC{x}\end{prooftree}").unwrap_err().message;
        assert_eq!(actual, r"\BinaryInfC needs 2 premise(s), but only 0 available");
        static MARKER_ONLY: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\t__gridcraft_report_probe_a_0__ needs {count} premise(s), but only {available} available\tSonde : {count} / {available}\n",
        )];
        let marker = fixture(MARKER_ONLY);
        assert_eq!(marker.template(&actual, &|_, _, value| Some(value.to_owned())), None);
        assert!(!diagnostic_translation_exists(&[&marker], PREMISES, &diagnostic_template_keys()));
        static GENERAL: &craft_i18n::Embedded =
            &[("fr", "", "@msg\t{command} needs {count} premise(s), but only {available} available\t{command} : {count} / {available}\n")];
        let general = fixture(GENERAL);
        assert!(diagnostic_translation_exists(&[&general], PREMISES, &diagnostic_template_keys()));
    }

    #[test]
    fn filesystem_fixtures_use_distinct_existing_roots() {
        let first = TestRoot::new("isolation");
        let second = TestRoot::new("isolation");
        assert_ne!(*first, *second);
        assert!(first.is_dir() && second.is_dir());
    }

    #[test]
    fn external_report_rejects_placeholder_mismatches() {
        let root = TestRoot::new("report");
        let locale = root.join("locales/fr");
        std::fs::create_dir_all(&locale).unwrap();
        std::fs::write(locale.join("gridcraft.tsv"), "@msg\tBad {name}\tCassé {other}\n").unwrap();

        let result = report_external(&root, &BTreeSet::new(), &BTreeSet::new());

        assert!(result.unwrap_err().contains("placeholders differ"));
    }

    #[test]
    fn external_report_ignores_common_rows_when_application_catalog_is_empty() {
        let root = TestRoot::new("empty-app");
        let locale = root.join("locales/fr");
        std::fs::create_dir_all(&locale).unwrap();
        std::fs::write(locale.join("gridcraft.tsv"), "").unwrap();
        std::fs::write(locale.join("common.tsv"), "\tPaste\tColler\n").unwrap();

        let report = report_external(&root, &BTreeSet::from(["Paste".to_owned()]), &BTreeSet::new()).unwrap();

        assert!(report.starts_with("i18n-report: 1 GridCraft interface strings across 0 craft-i18n catalogs"), "{report}");
        assert!(!report.contains("Coller"), "{report}");
    }

    #[cfg(unix)]
    #[test]
    fn external_report_rejects_locale_symlinks_outside_checkout() {
        use std::os::unix::fs::symlink;

        let root = TestRoot::new("report-link");
        let outside = TestRoot::new("report-outside");
        let locales = root.join("locales");
        let external_locale = outside.join("fr");
        std::fs::create_dir_all(&locales).unwrap();
        std::fs::create_dir_all(&external_locale).unwrap();
        std::fs::write(external_locale.join("gridcraft.tsv"), "\tPaste\tColler\n").unwrap();
        symlink(&external_locale, locales.join("fr")).unwrap();

        let result = report_external(&root, &BTreeSet::new(), &BTreeSet::new());

        assert!(result.unwrap_err().contains("outside"));
    }
}
