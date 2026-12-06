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

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use craft_i18n::I18n;

#[path = "../../crates/ui-egui/src/craft_i18n_policy.rs"]
mod craft_i18n_policy;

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
    let message_catalogs: Vec<_> = locales
        .iter()
        .map(|(code, common, app)| {
            let (catalog, problems) = I18n::from_owned(vec![(code.clone(), common.clone(), app.clone())], &[code.as_str()]);
            if !problems.is_empty() {
                return Err(format!("invalid craft-i18n catalog {code}: {}", problems.join("\n")));
            }
            let language = catalog.from_code(code).ok_or_else(|| format!("unsupported craft-i18n locale {code}"))?;
            Ok((code.clone(), catalog, language))
        })
        .collect::<Result<_, String>>()?;
    let codes: Vec<_> = locales.into_iter().map(|(code, _, _)| code).collect();
    Ok(render_external(&i18n, &codes, &message_catalogs, inventory, argument_help))
}

fn render_external(
    i18n: &I18n,
    locales: &[String],
    message_catalogs: &[(String, I18n, craft_i18n::Lang)],
    inventory: &BTreeSet<String>,
    argument_help: &BTreeSet<String>,
) -> String {
    let diagnostics = diagnostic_template_keys();
    let mut out = format!(
        "i18n-report: {} GridCraft interface strings across {} craft-i18n catalogs; missing rows show in English (legacy Rust fallback is not counted)\n",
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
            inventory.iter().filter(|key| !external_translation_exists_with_chain(i18n, language, key, true, &diagnostics, &message_chain)).collect();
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
            let missing: Vec<_> = argument_help.iter().filter(|key| !external_translation_exists(i18n, language, key, false, &diagnostics)).collect();
            let _ = writeln!(out, "    {code}: {} missing", missing.len());
            list(&mut out, missing.iter().map(|key| key.as_str()), missing.len());
        }
    }
    out
}

fn message_catalog_chain<'a>(code: &str, catalogs: &'a [(String, I18n, craft_i18n::Lang)]) -> Vec<(&'a str, &'a I18n, craft_i18n::Lang)> {
    let mut codes = vec![code];
    if let Some((parent, region)) = code.rsplit_once('-')
        && ((region.len() == 2 && region.bytes().all(|byte| byte.is_ascii_alphabetic()))
            || (region.len() == 3 && region.bytes().all(|byte| byte.is_ascii_digit())))
        && catalogs.iter().any(|(catalog, _, _)| catalog.eq_ignore_ascii_case(parent))
    {
        codes.push(parent);
    }
    codes
        .into_iter()
        .filter_map(|code| {
            catalogs.iter().find(|(catalog, _, _)| catalog.eq_ignore_ascii_case(code)).map(|(code, i18n, language)| (code.as_str(), i18n, *language))
        })
        .collect()
}

fn external_translation_exists(i18n: &I18n, language: craft_i18n::Lang, key: &str, include_messages: bool, diagnostics: &BTreeSet<String>) -> bool {
    let code = i18n.code(language).to_owned();
    let message_chain = [(code.as_str(), i18n, language)];
    external_translation_exists_with_chain(i18n, language, key, include_messages, diagnostics, &message_chain)
}

#[cfg(test)]
fn external_translation_exists_test(
    i18n: &I18n,
    language: craft_i18n::Lang,
    key: &str,
    include_messages: bool,
    diagnostics: &BTreeSet<String>,
) -> bool {
    external_translation_exists_with_chain(i18n, language, key, include_messages, diagnostics, &[("fr", i18n, language)])
}

fn external_translation_exists_with_chain(
    i18n: &I18n,
    language: craft_i18n::Lang,
    key: &str,
    include_messages: bool,
    diagnostics: &BTreeSet<String>,
    message_chain: &[(&str, &I18n, craft_i18n::Lang)],
) -> bool {
    let uses_message_lookup = include_messages
        && diagnostics.contains(key)
        && !matches!(key, "missing picture {target}" | "chart {target} has no supported plot and was skipped");
    if uses_message_lookup && diagnostics.contains(key) {
        return diagnostic_translation_exists(message_chain, key, diagnostics);
    }
    let (context, source) = key.rsplit_once('|').unwrap_or(("", key));
    i18n.get(language, context, source).is_some()
        || i18n.get(language, "", source).is_some()
        || (uses_message_lookup && context.is_empty() && (i18n.message_exact(language, source).is_some() || i18n.message(language, source) != source))
}

fn diagnostic_translation_exists(chain: &[(&str, &I18n, craft_i18n::Lang)], key: &str, templates: &BTreeSet<String>) -> bool {
    let dynamic_template = templates.contains(key) && key.contains('{') && !equation_message_keys().contains(key);
    let equation_template = equation_template_keys().contains(key);
    let message = key.to_owned();
    for (code, i18n, language) in chain {
        if equation_template || dynamic_template {
            match dynamic_template_translated(i18n, *language, key) {
                Some(true) => return true,
                Some(false) => return false,
                None if known_template_matches(i18n, *language, code, templates, &fill_template_with_sample(key, 'a', None).0) => {
                    return false;
                }
                None => continue,
            }
        }
        if !dynamic_template && let Some(exact) = i18n.get(*language, "", key) {
            return exact != key;
        }
        if !dynamic_template && let Some(exact) = i18n.message_exact(*language, key) {
            return exact != key;
        }
        if matches!(
            key,
            "a linked (not embedded) picture was skipped"
                | "XLSB module sheets were skipped."
                | "XLSB non-worksheet sheets were skipped."
                | "unsupported XLSB future-record and alternate-content blocks were skipped"
                | "Invalid XLSB merged ranges were skipped."
                | "a histogram, waterfall, treemap… chart without its chart part was skipped"
                | "grouped shapes are not supported and were skipped"
                | "an embedded object (diagram, OLE…) was skipped"
        ) {
            continue;
        }
        let template_match = Cell::new(false);
        let translated = i18n.message_with(*language, &message, &|_, capture, value| {
            template_match.set(true);
            if equation_template || !matches!(capture, "token" | "expected" | "actual") {
                Some(value.to_owned())
            } else {
                chain
                    .iter()
                    .find_map(|(_, catalog, locale)| {
                        catalog.get(*locale, "", value).map(str::to_owned).or_else(|| catalog.message_exact(*locale, value))
                    })
                    .or_else(|| Some(value.to_owned()))
            }
        });
        if translated != message {
            return true;
        }
        if template_match.get() || (!equation_template && known_template_matches(i18n, *language, code, templates, key)) {
            return false;
        }
    }
    if dynamic_template && equation_template {
        return chain.iter().find_map(|(_, i18n, language)| i18n.get(*language, "", key).map(|translation| translation != key)).unwrap_or(false);
    }
    false
}

fn dynamic_template_translated(i18n: &I18n, language: craft_i18n::Lang, template: &str) -> Option<bool> {
    let (_, slots) = fill_template_with_sample(template, 'a', None);
    for slot in 0..slots {
        let mut matched_any = false;
        let mut translated_every_count = true;
        for count in 0..=1000 {
            let (message, _) = fill_template_with_sample(template, 'a', Some((slot, count)));
            let matched = Cell::new(false);
            let output = i18n.message_with(language, &message, &|_, _, value| {
                matched.set(true);
                Some(value.to_owned())
            });
            matched_any |= matched.get() || output != message;
            translated_every_count &= output != message;
        }
        if matched_any {
            return Some(translated_every_count);
        }
    }

    let mut translated = true;
    let mut template_matched = false;
    for probe in ['a', 'b'] {
        let (message, _) = fill_template_with_sample(template, probe, None);
        let matched = Cell::new(false);
        let output = i18n.message_with(language, &message, &|_, _, value| {
            matched.set(true);
            Some(value.to_owned())
        });
        translated &= output != message;
        template_matched |= matched.get();
    }
    if translated {
        return Some(true);
    }
    if template_matched {
        return Some(false);
    }
    None
}

fn fill_template_with_sample(template: &str, probe: char, numeric_slot: Option<(usize, u64)>) -> (String, usize) {
    let mut filled = String::with_capacity(template.len());
    let mut values = BTreeMap::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        filled.push_str(before);
        match after.split_once('}').filter(|(name, _)| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'_')) {
            Some((name, tail)) => {
                let index = values.len();
                let sample = values.entry(name).or_insert_with(|| {
                    numeric_slot
                        .filter(|(slot, _)| *slot == index)
                        .map_or_else(|| format!("__gridcraft_report_probe_{probe}_{index}__"), |(_, value)| value.to_string())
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
    (filled, values.len())
}

fn known_template_matches(i18n: &I18n, language: craft_i18n::Lang, code: &str, templates: &BTreeSet<String>, key: &str) -> bool {
    let mut marker = "\u{e000}".to_owned();
    while key.contains(&marker) {
        marker.push('\u{e000}');
    }
    let rows = templates
        .iter()
        .filter(|template| i18n.get(language, "@msg", template).is_some())
        .map(|template| format!("@msg\t{template}\t{marker}{template}\n"))
        .collect::<String>();
    if rows.is_empty() {
        return false;
    }
    let (catalog, problems) = I18n::from_owned(vec![(code.to_owned(), String::new(), rows)], &[code]);
    if !problems.is_empty() {
        return false;
    }
    let Some(language) = catalog.from_code(code) else { return false };
    catalog.message_with(language, key, &|_, _, value| Some(value.to_owned())).starts_with(&marker)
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

    #[test]
    fn external_coverage_matches_runtime_lookup_channels_and_literal_pipes() {
        let catalogs: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "menu\tSave\tEnregistrer\n@msg\tmissing `area` (rows|columns|values|filters)\tZone manquante\n@msg\tmissing picture {target}\tImage absente {target}\n@msg\tunexpected {token}\tInattendu {token}\n",
        )];
        let (i18n, problems) = I18n::new(catalogs, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        let diagnostics = diagnostic_template_keys();
        assert!(diagnostics.contains("Double superscript"));
        assert!(diagnostics.contains("Expected URL"));
        assert_eq!(i18n.message_exact(fr, "missing `area` (rows|columns|values|filters)"), Some("Zone manquante".to_owned()));
        assert!(external_translation_exists_test(&i18n, fr, "menu|Save", true, &diagnostics));
        assert!(external_translation_exists_test(&i18n, fr, "missing `area` (rows|columns|values|filters)", true, &diagnostics));
        assert!(!external_translation_exists_test(&i18n, fr, "missing picture {target}", true, &diagnostics));
        assert!(external_translation_exists_test(&i18n, fr, "unexpected end of formula", true, &diagnostics));

        let plain_templates: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "\tbad number `{number}`\tNombre erroné `{number}`\n\tUI format {name}\tFormat {name}\n\tSelect a chart first.\tSélectionnez un graphique.\n",
        )];
        let (plain_i18n, problems) = I18n::new(plain_templates, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = plain_i18n.from_code("fr").unwrap();
        assert!(!external_translation_exists_test(&plain_i18n, fr, "bad number `{number}`", true, &diagnostics));
        assert!(external_translation_exists_test(&plain_i18n, fr, "UI format {name}", true, &diagnostics));
        assert!(external_translation_exists_test(&plain_i18n, fr, "Select a chart first.", true, &diagnostics));

        let message_only_ui_template: &craft_i18n::Embedded = &[("fr", "", "@msg\tUI format {name}\tFormat {name}\n")];
        let (message_only_i18n, problems) = I18n::new(message_only_ui_template, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(!external_translation_exists_test(
            &message_only_i18n,
            message_only_i18n.from_code("fr").unwrap(),
            "UI format {name}",
            true,
            &diagnostics
        ));

        let message_templates: &craft_i18n::Embedded = &[("fr", "", "@msg\tbad number `{number}`\tNombre erroné `{number}`\n")];
        let (message_i18n, problems) = I18n::new(message_templates, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(external_translation_exists_test(&message_i18n, message_i18n.from_code("fr").unwrap(), "bad number `{number}`", true, &diagnostics));

        let identity_template: &craft_i18n::Embedded = &[("fr", "", "@msg\tbad number `{number}`\tbad number `{number}`\n")];
        let (identity_i18n, problems) = I18n::new(identity_template, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(!external_translation_exists_test(
            &identity_i18n,
            identity_i18n.from_code("fr").unwrap(),
            "bad number `{number}`",
            true,
            &diagnostics
        ));

        let plain_catalog: &craft_i18n::Embedded = &[("fr", "", "\tmissing `area` (rows|columns|values|filters)\tZone simple\n")];
        let (plain_i18n, problems) = I18n::new(plain_catalog, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(external_translation_exists(
            &plain_i18n,
            plain_i18n.from_code("fr").unwrap(),
            "missing `area` (rows|columns|values|filters)",
            true,
            &diagnostics
        ));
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
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (single, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let single_language = single.from_code("fr").unwrap();
        let message_catalogs = vec![("fr".to_owned(), single, single_language)];
        let inventory = BTreeSet::from(["Open".into(), "dialog|Save".into(), "menu|Save".into(), "Bad {name}".into(), "Missing".into()]);
        let argument_help = BTreeSet::from(["Open".into(), "Save".into(), "Bad {name}".into(), "Missing help".into()]);
        let report = render_external(&i18n, &["fr".into()], &message_catalogs, &inventory, &argument_help);
        assert!(report.starts_with("i18n-report: 5 GridCraft interface strings across 1 craft-i18n catalogs"), "{report}");
        assert!(report.contains("  fr: 2 missing\n      \"Missing\"\n      \"dialog|Save\"\n"), "{report}");
        assert!(report.contains("function argument help: 4 English keys"), "{report}");
        assert!(report.contains("    fr: 2 missing\n      \"Missing help\"\n      \"Save\"\n"), "{report}");
    }

    #[test]
    fn regional_identity_message_template_shadows_parent_exact_message_in_report() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tunexpected {token}\tunexpected {token}\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tunexpected A\tInesperado A\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let chain = [("pt-br", &regional, regional.from_code("pt-br").unwrap()), ("pt", &parent, parent.from_code("pt").unwrap())];
        assert!(!diagnostic_translation_exists(&chain, "unexpected A", &diagnostic_template_keys()));
    }

    #[test]
    fn captured_message_rows_are_counted_like_runtime_translations() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tunexpected {token}\tunexpected {token}\n@msg\tend of formula\tfin de la formule\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let locale = i18n.from_code("fr").unwrap();
        let chain = [("fr", &i18n, locale)];
        assert!(diagnostic_translation_exists(&chain, "unexpected end of formula", &diagnostic_template_keys()));
    }

    #[test]
    fn counted_message_rows_match_numeric_capture_aliases_in_report() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msgplural\tprooftree ended with {n} proof stack item(s), expected 1|prooftree ended with {n} proof stack item(s), expected 1\t{n} élément de pile|{n} éléments de pile\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        let key = "prooftree ended with {count} proof stack item(s), expected 1";
        assert!(diagnostic_translation_exists(&[("fr", &i18n, fr)], key, &BTreeSet::from([key.to_owned()])));
    }

    #[test]
    fn translated_text_probe_does_not_hide_identity_counted_template() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msgplural\tExpected {n} item(s)|Expected {n} item(s)\tExpected {n} item(s)|Expected {n} item(s)\n@msg\tExpected {count} item(s)\tCompteur {count} item(s)\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert_eq!(i18n.message(fr, "Expected 2 item(s)"), "Expected 2 item(s)");
        assert_eq!(i18n.message(fr, "Expected __gridcraft_report_probe_a_0__ item(s)"), "Compteur __gridcraft_report_probe_a_0__ item(s)");
        assert_eq!(dynamic_template_translated(&i18n, fr, "Expected {count} item(s)"), Some(false));
    }

    #[test]
    fn counted_message_rows_match_numeric_captures_quoted_in_report() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("fr", "", "@msgplural\tInvalid size: '{n}'|Invalid size: '{n}'\tTaille invalide : '{n}'|Taille invalide : '{n}'\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        let key = "Invalid size: '{size}'";
        assert!(diagnostic_translation_exists(&[("fr", &i18n, fr)], key, &BTreeSet::from([key.to_owned()])));
    }

    #[test]
    fn quoted_regional_identity_template_shadows_parent_translation() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tno sheet named `{sheet}`\tno sheet named `{sheet}`\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tno sheet named `{sheet}`\tPlanilha não encontrada: `{sheet}`\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let chain = [("pt-br", &regional, regional.from_code("pt-br").unwrap()), ("pt", &parent, parent.from_code("pt").unwrap())];
        assert!(!diagnostic_translation_exists(&chain, "no sheet named `{sheet}`", &diagnostic_template_keys()));
        assert!(!diagnostic_translation_exists(&chain, "no sheet named `Sheet1`", &diagnostic_template_keys()));
    }

    #[test]
    fn exact_message_rows_for_ui_errors_are_counted_as_translations() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "@msg\tSelect a chart first.\tSélectionnez un graphique.\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert_eq!(i18n.message_exact(fr, "Select a chart first."), Some("Sélectionnez un graphique.".into()));
        assert!(external_translation_exists_test(&i18n, fr, "Select a chart first.", true, &diagnostic_template_keys()));
    }

    #[test]
    fn import_warning_coverage_requires_an_exact_row() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "@msg\ta linked {rest}\tImage liée {rest}\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        let warning = "a linked (not embedded) picture was skipped";
        assert_eq!(i18n.message(fr, warning), "Image liée (not embedded) picture was skipped");
        assert!(!external_translation_exists_test(&i18n, fr, warning, true, &diagnostic_template_keys()));
    }

    #[test]
    fn import_warning_coverage_falls_back_to_parent_catalogs() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "")];
        static PARENT: &craft_i18n::Embedded =
            &[("pt", "", "@msg\ta linked (not embedded) picture was skipped\tUma imagem vinculada foi ignorada\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let chain = [("pt-br", &regional, regional.from_code("pt-br").unwrap()), ("pt", &parent, parent.from_code("pt").unwrap())];
        let warning = "a linked (not embedded) picture was skipped";
        assert!(diagnostic_translation_exists(&chain, warning, &diagnostic_template_keys()));
    }

    #[test]
    fn exact_message_rows_for_equation_errors_are_counted_as_translations() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "@msg\tDouble superscript\tExposant double\n@msg\tExpected URL\tURL attendu\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(external_translation_exists_test(&i18n, fr, "Double superscript", true, &diagnostic_template_keys()));
        assert!(external_translation_exists_test(&i18n, fr, "Expected URL", true, &diagnostic_template_keys()));
    }

    #[test]
    fn exact_message_rows_for_formula_and_import_warnings_are_counted() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tThe formula is empty.\tLa formule est vide.\n@msg\tThe workbook is protected and cannot be changed.\tLe classeur est protégé et ne peut pas être modifié.\n@msg\ta linked (not embedded) picture was skipped\tUne image liée a été ignorée.\n@msg\tXLSB module sheets were skipped.\tLes feuilles de module XLSB ont été ignorées.\n@msg\tXLSB non-worksheet sheets were skipped.\tLes feuilles XLSB non-worksheet ont été ignorées.\n@msg\tInvalid XLSB merged ranges were skipped.\tLes plages fusionnées XLSB invalides ont été ignorées.\n@msg\tThere's a problem with this formula:\tProblème dans la formule :\n@msg\tarray rows must have the same length\tLes lignes du tableau doivent avoir la même longueur\n@msg\tformula is nested too deeply\tLa formule est trop imbriquée\n@msg\tinvalid 3-D reference\tRéférence 3D invalide\n@msg\ttoo many arguments\tTrop d'arguments\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        let diagnostics = diagnostic_template_keys();
        assert!(external_translation_exists_test(&i18n, fr, "The formula is empty.", true, &diagnostics));
        assert!(diagnostics.contains("The workbook is protected and cannot be changed."));
        assert!(external_translation_exists_test(&i18n, fr, "The workbook is protected and cannot be changed.", true, &diagnostics));
        assert!(external_translation_exists_test(&i18n, fr, "a linked (not embedded) picture was skipped", true, &diagnostics));
        assert!(diagnostics.contains("XLSB module sheets were skipped."));
        assert!(external_translation_exists_test(&i18n, fr, "XLSB module sheets were skipped.", true, &diagnostics));
        assert!(diagnostics.contains("XLSB non-worksheet sheets were skipped."));
        assert!(external_translation_exists_test(&i18n, fr, "XLSB non-worksheet sheets were skipped.", true, &diagnostics));
        assert!(diagnostics.contains("Invalid XLSB merged ranges were skipped."));
        assert!(external_translation_exists_test(&i18n, fr, "Invalid XLSB merged ranges were skipped.", true, &diagnostics));
        assert!(external_translation_exists_test(&i18n, fr, "There's a problem with this formula:", true, &diagnostics));
        for key in ["array rows must have the same length", "formula is nested too deeply", "invalid 3-D reference", "too many arguments"] {
            assert!(diagnostics.contains(key), "{key} is missing from diagnostic inventory");
            assert!(external_translation_exists_test(&i18n, fr, key, true, &diagnostics), "{key}");
        }
    }

    #[test]
    fn exact_message_row_for_xlsb_record_warning_is_counted() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tunsupported XLSB future-record and alternate-content blocks were skipped\tLes blocs XLSB non pris en charge ont été ignorés\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        let key = "unsupported XLSB future-record and alternate-content blocks were skipped";
        let diagnostics = diagnostic_template_keys();
        assert!(diagnostics.contains(key));
        assert!(external_translation_exists_test(&i18n, fr, key, true, &diagnostics));
    }

    #[test]
    fn exact_message_rows_for_fixed_drawing_warnings_are_counted() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\ta histogram, waterfall, treemap… chart without its chart part was skipped\tGraphique ignoré\n@msg\tgrouped shapes are not supported and were skipped\tFormes groupées ignorées\n@msg\tan embedded object (diagram, OLE…) was skipped\tObjet incorporé ignoré\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        let diagnostics = diagnostic_template_keys();
        for key in [
            "a histogram, waterfall, treemap… chart without its chart part was skipped",
            "grouped shapes are not supported and were skipped",
            "an embedded object (diagram, OLE…) was skipped",
        ] {
            assert!(diagnostics.contains(key), "{key} missing from diagnostic inventory");
            assert!(external_translation_exists_test(&i18n, fr, key, true, &diagnostics), "{key}");
        }
    }

    #[test]
    fn fixed_equation_message_with_braces_uses_plain_lookup() {
        let key = "{subarray} can contain only one column";
        static PLAIN: &craft_i18n::Embedded = &[("fr", "", "\t{subarray} can contain only one column\t{subarray} ne peut contenir qu'une colonne\n")];
        let (i18n, problems) = I18n::new(PLAIN, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(external_translation_exists_test(&i18n, fr, key, true, &diagnostic_template_keys()));
    }

    #[test]
    fn equation_template_rows_match_runtime_lookup() {
        let template = "Invalid color: '{color}'";
        assert!(diagnostic_template_keys().contains(template));

        static MESSAGE: &craft_i18n::Embedded = &[("fr", "", "@msg\tInvalid color: '{color}'\tCouleur invalide : '{color}'\n")];
        let (i18n, problems) = I18n::new(MESSAGE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(external_translation_exists_test(&i18n, fr, template, true, &diagnostic_template_keys()));

        static PLAIN: &craft_i18n::Embedded = &[("fr", "", "\tInvalid color: '{color}'\tCouleur invalide : '{color}'\n")];
        let (i18n, problems) = I18n::new(PLAIN, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(external_translation_exists_test(&i18n, fr, template, true, &diagnostic_template_keys()));
    }

    #[test]
    fn equation_template_coverage_requires_a_runtime_shaped_message() {
        let template = "Undefined control sequence: {name}";
        static LITERAL: &craft_i18n::Embedded = &[("fr", "", "@msg\tUndefined control sequence: {{name}}\tSéquence inconnue : {{name}}\n")];
        let (i18n, problems) = I18n::new(LITERAL, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(!external_translation_exists_test(&i18n, fr, template, true, &diagnostic_template_keys()));

        static MESSAGE: &craft_i18n::Embedded = &[("fr", "", "@msg\tUndefined control sequence: {name}\tSéquence inconnue : {name}\n")];
        let (i18n, problems) = I18n::new(MESSAGE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(external_translation_exists_test(&i18n, fr, template, true, &diagnostic_template_keys()));

        static RENAMED_CAPTURE: &craft_i18n::Embedded = &[("fr", "", "@msg\tUndefined control sequence: {other}\tSéquence inconnue : {other}\n")];
        let (i18n, problems) = I18n::new(RENAMED_CAPTURE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(external_translation_exists_test(&i18n, fr, template, true, &diagnostic_template_keys()));

        let repeated_template = "Too many math in a row: expected {expected}, but got {got}";
        static REPEATED_CAPTURE: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tToo many math in a row: expected {x}, but got {x}\tTrop de mathématiques en ligne\n")];
        let (i18n, problems) = I18n::new(REPEATED_CAPTURE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(!external_translation_exists_test(&i18n, fr, repeated_template, true, &diagnostic_template_keys()));

        static DISTINCT_CAPTURE: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tToo many math in a row: expected {expected}, but got {got}\tTrop de mathématiques : attendu {expected}, reçu {got}\n",
        )];
        let (i18n, problems) = I18n::new(DISTINCT_CAPTURE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(external_translation_exists_test(&i18n, fr, repeated_template, true, &diagnostic_template_keys()));

        static FIXED: &craft_i18n::Embedded = &[("fr", "", "@msg\tUndefined control sequence: sample\tSéquence inconnue : sample\n")];
        let (i18n, problems) = I18n::new(FIXED, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(!external_translation_exists_test(&i18n, fr, template, true, &diagnostic_template_keys()));

        static IDENTITY_WITH_CAPTURE_TRANSLATION: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tUndefined control sequence: {name}\tUndefined control sequence: {name}\n\tsample\téchantillon\n")];
        let (i18n, problems) = I18n::new(IDENTITY_WITH_CAPTURE_TRANSLATION, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(!external_translation_exists_test(&i18n, fr, template, true, &diagnostic_template_keys()));
    }

    #[test]
    fn equation_template_coverage_handles_backslashes_in_template_text() {
        let template = r"Got function '{function}' with no arguments as \tag";
        assert!(equation_template_keys().contains(template));
        static CATALOG: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tGot function '{function}' with no arguments as \\\\tag\tFonction '{function}' sans argument en \\\\tag\n")];
        let (i18n, problems) = I18n::new(CATALOG, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(external_translation_exists_test(&i18n, fr, template, true, &diagnostic_template_keys()));
    }

    #[test]
    fn dynamic_engine_template_coverage_uses_filled_messages() {
        let template = "no sheet named `{sheet}`";
        assert!(diagnostic_template_keys().contains(template));

        static LITERAL: &craft_i18n::Embedded = &[("fr", "", "@msg\tno sheet named `{{sheet}}`\tAucune feuille littérale\n")];
        let (i18n, problems) = I18n::new(LITERAL, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(!external_translation_exists_test(&i18n, fr, template, true, &diagnostic_template_keys()));

        static MESSAGE: &craft_i18n::Embedded = &[("fr", "", "@msg\tno sheet named `{name}`\tFeuille inconnue : `{name}`\n")];
        let (i18n, problems) = I18n::new(MESSAGE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(external_translation_exists_test(&i18n, fr, template, true, &diagnostic_template_keys()));
    }

    #[test]
    fn quoted_equation_identity_template_shadows_parent_translation() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tInvalid color: '{color}'\tInvalid color: '{color}'\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tInvalid color: '{color}'\tCor inválida: '{color}'\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let regional_locale = regional.from_code("pt-br").unwrap();
        let parent_locale = parent.from_code("pt").unwrap();
        let message = "Invalid color: 'zz!'";
        let capture_seen = Cell::new(false);
        assert_eq!(
            regional.message_with(regional_locale, message, &|_, _, _| {
                capture_seen.set(true);
                None
            }),
            message
        );
        assert!(!capture_seen.get());
        assert_eq!(parent.message_with(parent_locale, message, &|_, _, _| None), "Cor inválida: 'zz!'");
        let regional_only = [("pt-br", &regional, regional_locale)];
        assert!(!diagnostic_translation_exists(&regional_only, "Invalid color: '{color}'", &diagnostic_template_keys()));
        let chain = [("pt-br", &regional, regional_locale), ("pt", &parent, parent_locale)];

        assert!(!diagnostic_translation_exists(&chain, "Invalid color: '{color}'", &diagnostic_template_keys()));
    }

    #[test]
    fn regional_identity_equation_template_stops_fallback() {
        let template = "Undefined control sequence: {name}";
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tUndefined control sequence: {name}\tUndefined control sequence: {name}\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tUndefined control sequence: {name}\tSequência de controle indefinida: {name}\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let chain = [("pt-br", &regional, regional.from_code("pt-br").unwrap()), ("pt", &parent, parent.from_code("pt").unwrap())];
        assert!(!diagnostic_translation_exists(&chain, template, &diagnostic_template_keys()));
    }

    #[test]
    fn parent_equation_message_precedes_regional_plain_template_fallback() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "\tInvalid color: '{color}'\tInvalid color: '{color}'\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tInvalid color: '{color}'\tCor inválida: '{color}'\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let chain = [("pt-br", &regional, regional.from_code("pt-br").unwrap()), ("pt", &parent, parent.from_code("pt").unwrap())];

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
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT_PLAIN, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let regional_locale = regional.from_code("pt-br").unwrap();
        let parent_locale = parent.from_code("pt").unwrap();
        let chain = [("pt-br", &regional, regional_locale), ("pt", &parent, parent_locale)];

        assert!(!external_translation_exists_with_chain(&regional, regional_locale, key, true, &diagnostic_template_keys(), &chain));

        let (regional_plain, problems) = I18n::new(REGIONAL_PLAIN, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent_message, problems) = I18n::new(PARENT_MESSAGE, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let regional_locale = regional_plain.from_code("pt-br").unwrap();
        let chain = [("pt-br", &regional_plain, regional_locale), ("pt", &parent_message, parent_message.from_code("pt").unwrap())];
        assert!(!external_translation_exists_with_chain(&regional_plain, regional_locale, key, true, &diagnostic_template_keys(), &chain));
    }

    #[test]
    fn regional_pivot_message_template_precedes_parent_identity_row() {
        let key = "missing `area` (rows|columns|values|filters)";
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tmissing {parameter}\tFalta {parameter}\n")];
        static PARENT: &craft_i18n::Embedded =
            &[("pt", "", "@msg\tmissing `area` (rows|columns|values|filters)\tmissing `area` (rows|columns|values|filters)\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let regional_locale = regional.from_code("pt-br").unwrap();
        let chain = [("pt-br", &regional, regional_locale), ("pt", &parent, parent.from_code("pt").unwrap())];

        assert!(external_translation_exists_with_chain(&regional, regional_locale, key, true, &diagnostic_template_keys(), &chain));
    }

    #[test]
    fn regional_identity_pivot_message_blocks_parent_template_fallback() {
        let key = "missing `area` (rows|columns|values|filters)";
        static REGIONAL: &craft_i18n::Embedded =
            &[("pt-br", "", "@msg\tmissing `area` (rows|columns|values|filters)\tmissing `area` (rows|columns|values|filters)\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tmissing {parameter}\tFalta {parameter}\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let regional_locale = regional.from_code("pt-br").unwrap();
        let chain = [("pt-br", &regional, regional_locale), ("pt", &parent, parent.from_code("pt").unwrap())];

        assert!(!external_translation_exists_with_chain(&regional, regional_locale, key, true, &diagnostic_template_keys(), &chain));
    }

    #[test]
    fn plain_rows_do_not_cover_dynamic_diagnostic_templates() {
        static PLAIN: &craft_i18n::Embedded = &[("fr", "", "\tno sheet named `{sheet}`\tFeuille introuvable\n")];
        let (i18n, problems) = I18n::new(PLAIN, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(!external_translation_exists_test(&i18n, fr, "no sheet named `{sheet}`", true, &diagnostic_template_keys()));

        static MESSAGE: &craft_i18n::Embedded = &[("fr", "", "@msg\tno sheet named `{sheet}`\tFeuille introuvable : `{sheet}`\n")];
        let (i18n, problems) = I18n::new(MESSAGE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let fr = i18n.from_code("fr").unwrap();
        assert!(external_translation_exists_test(&i18n, fr, "no sheet named `{sheet}`", true, &diagnostic_template_keys()));
    }

    #[test]
    fn regional_identity_template_with_different_capture_blocks_parent_exact_translation() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tunexpected {other}\tunexpected {other}\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tunexpected end of formula\tFim inesperado\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let chain = [("pt-br", &regional, regional.from_code("pt-br").unwrap()), ("pt", &parent, parent.from_code("pt").unwrap())];
        assert!(!diagnostic_translation_exists(&chain, "unexpected end of formula", &diagnostic_template_keys()));
    }

    #[test]
    fn any_known_regional_identity_template_blocks_parent_fallback() {
        static REGIONAL: &craft_i18n::Embedded =
            &[("pt-br", "", "@msg\tunexpected {other}\tunexpected {other}\n@msg\tunexpected {token}\tunexpected {token}\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tunexpected end of formula\tFim inesperado\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let chain = [("pt-br", &regional, regional.from_code("pt-br").unwrap()), ("pt", &parent, parent.from_code("pt").unwrap())];
        assert!(!diagnostic_translation_exists(&chain, "unexpected end of formula", &diagnostic_template_keys()));
    }

    #[test]
    fn external_report_rejects_placeholder_mismatches() {
        let root = env::temp_dir().join(format!("gridcraft-i18n-report-{}", std::process::id()));
        let locale = root.join("locales/fr");
        std::fs::create_dir_all(&locale).unwrap();
        std::fs::write(locale.join("gridcraft.tsv"), "@msg\tBad {name}\tCassé {other}\n").unwrap();

        let result = report_external(&root, &BTreeSet::new(), &BTreeSet::new());
        std::fs::remove_dir_all(&root).unwrap();

        assert!(result.unwrap_err().contains("placeholders differ"));
    }

    #[test]
    fn external_report_ignores_common_rows_when_application_catalog_is_empty() {
        let root = env::temp_dir().join(format!("gridcraft-i18n-empty-app-{}", std::process::id()));
        let locale = root.join("locales/fr");
        std::fs::create_dir_all(&locale).unwrap();
        std::fs::write(locale.join("gridcraft.tsv"), "").unwrap();
        std::fs::write(locale.join("common.tsv"), "\tPaste\tColler\n").unwrap();

        let report = report_external(&root, &BTreeSet::from(["Paste".to_owned()]), &BTreeSet::new()).unwrap();
        std::fs::remove_dir_all(&root).unwrap();

        assert!(report.starts_with("i18n-report: 1 GridCraft interface strings across 0 craft-i18n catalogs"), "{report}");
        assert!(!report.contains("Coller"), "{report}");
    }

    #[cfg(unix)]
    #[test]
    fn external_report_rejects_locale_symlinks_outside_checkout() {
        use std::os::unix::fs::symlink;

        let suffix = std::process::id();
        let root = env::temp_dir().join(format!("gridcraft-i18n-report-link-{suffix}"));
        let outside = env::temp_dir().join(format!("gridcraft-i18n-report-outside-{suffix}"));
        let locales = root.join("locales");
        let external_locale = outside.join("fr");
        std::fs::create_dir_all(&locales).unwrap();
        std::fs::create_dir_all(&external_locale).unwrap();
        std::fs::write(external_locale.join("gridcraft.tsv"), "\tPaste\tColler\n").unwrap();
        symlink(&external_locale, locales.join("fr")).unwrap();

        let result = report_external(&root, &BTreeSet::new(), &BTreeSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();

        assert!(result.unwrap_err().contains("outside"));
    }
}
