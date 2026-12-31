//! `cargo xtask i18n-report`: the interface strings each language doesn't translate yet, read from
//! the catalogs in `crates/ui-egui/src/i18n/`. Missing translations do not fail the report.
//! With the engine feature, explicit invalid catalogs/configuration return errors.
//! `cargo xtask ci` runs it first so the list shows in the gate log.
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
#[cfg(feature = "engine")]
use std::sync::Arc;

#[cfg(feature = "engine")]
use craft_i18n::I18n;

#[cfg(any(test, feature = "engine"))]
#[path = "../../crates/ui-egui/src/craft_i18n_policy.rs"]
mod craft_i18n_policy;

#[cfg(feature = "engine")]
#[path = "../../crates/ui-egui/src/i18n/fallback.rs"]
mod fallback;
#[cfg(feature = "engine")]
#[path = "legacy_i18n.rs"]
mod legacy_i18n;

#[cfg(all(test, feature = "engine"))]
#[path = "../../crates/ui-egui/src/i18n/fallback_cases.rs"]
mod fallback_cases;

/// Missing keys listed per language; the rest are counted.
const LIST_CAP: usize = 50;

pub fn run(root: &Path) -> Result<(), String> {
    let dir = root.join("crates/ui-egui/src/i18n");
    let mut catalogs = BTreeMap::new();
    let mut help = BTreeMap::new();
    let inventory_path = dir.join("keys.rs");
    let source = std::fs::read_to_string(&inventory_path).map_err(|e| format!("can't read {}: {e}", inventory_path.display()))?;
    let inventory = inventory_keys(&source).map_err(|e| format!("{}: {e}", inventory_path.display()))?;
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
            Ok(languages) => {
                #[cfg(feature = "engine")]
                {
                    let shared = shared_catalogs(Path::new(&checkout), &languages)?;
                    add_shared_reference(&mut catalogs, &shared, &inventory);
                }
                #[cfg(not(feature = "engine"))]
                print!("{}", count_shared(&mut catalogs, Path::new(&checkout), &languages));
            }
            Err(e) => return Err(format!("cannot read {}: {e}", source.display())),
        }
    }
    print!("{}", render(&catalogs, &inventory));
    print!("{}", function_help(&help));
    print!("{}", argument_help(&catalogs));
    Ok(())
}

/// Counts the shared catalogs in `checkout` as the app does. Returns a note for the report when it
/// can't: a build drops the whole checkout when one catalog can't be read, so none is counted.
#[cfg(all(test, feature = "engine"))]
fn count_shared(catalogs: &mut BTreeMap<String, BTreeSet<String>>, checkout: &Path, languages: &str) -> String {
    match shared_catalogs(checkout, languages) {
        Ok(shared) => {
            let inventory = inventory_keys(include_str!("../../crates/ui-egui/src/i18n/keys.rs")).unwrap_or_default();
            add_shared_reference(catalogs, &shared, &inventory);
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
    code: String,
    /// `common.tsv`, the rows every Craft app shares.
    common: BTreeSet<String>,
    /// `gridcraft.tsv`.
    app: BTreeSet<String>,
    message_catalogs: Arc<Vec<MessageCatalog>>,
}

#[cfg(feature = "engine")]
#[path = "../../crates/ui-egui/src/i18n/messages.rs"]
mod messages;
#[cfg(feature = "engine")]
use messages::MessageCatalog;

/// The craft-i18n catalogs of the languages `i18n.rs` (`languages`) has a code for. `pt-br` also has
/// the rows of `pt`, the locale the app's lookup falls back to. `craft-i18n-build` picks and checks
/// the files, as in the app's build, so a checkout the build drops (a relative path, a catalog that
/// is too large or can't be read) is an error here.
#[cfg(feature = "engine")]
fn shared_catalogs(checkout: &Path, languages: &str) -> Result<BTreeMap<String, Shared>, String> {
    craft_i18n_policy::check_checkout(checkout)?;
    // The helper also writes the table a build includes, which the report has no use for. The folder
    // must be new, so nothing planted in a shared temporary folder is written through.
    let scratch = std::env::temp_dir().join(format!("gridcraft-i18n-report-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir(&scratch).map_err(|e| format!("cannot create {}: {e}", scratch.display()))?;
    let locales = craft_i18n_build::Catalogs::new("gridcraft").dir(checkout).required(true).write(scratch.join("craft_i18n.rs"));
    let _ = std::fs::remove_dir_all(&scratch);
    let mut found = BTreeMap::new();
    let mut owned = Vec::new();
    for locale in locales.map_err(|e| e.to_string())? {
        let common_text = catalog_text(locale.shared.as_deref())?.unwrap_or_default();
        let app_text = catalog_text(locale.app.as_deref())?.unwrap_or_default();
        let rows = (tsv_keys(&common_text), tsv_keys(&app_text), locale.offered());
        owned.push((locale.code.clone(), common_text, app_text));
        found.insert(locale.code, rows);
    }
    let offered: Vec<_> = found.iter().filter(|(_, (_, _, offered))| *offered).map(|(code, _)| code.as_str()).collect();
    let (diagnostics, problems) = I18n::from_owned(owned.clone(), &offered);
    if !problems.is_empty() {
        return Err(format!("invalid craft-i18n catalogs: {}", problems.join("; ")));
    }
    let diagnostics = Arc::new(diagnostics);
    let message_catalogs = owned
        .iter()
        .map(|(code, common, app)| {
            let catalog = MessageCatalog::new(code, common, app)?;
            let problems = catalog.i18n.check_all();
            if !problems.is_empty() {
                return Err(format!("invalid craft-i18n catalog {code}: {problems:?}"));
            }
            Ok(catalog)
        })
        .collect::<Result<Vec<_>, String>>()?;
    let message_catalogs = Arc::new(message_catalogs);
    let mut out = BTreeMap::new();
    for (locale, (common, app, offered)) in &found {
        let code = match locale.as_str() {
            "pt-br" => "pt",
            "zh-hans" => "zh",
            "sr-latn" => "sr",
            "pt" if !found.contains_key("pt-br") => "pt",
            "pt" | "zh" | "sr" => continue,
            other => other,
        };
        if !offered {
            continue;
        }
        if !languages.contains(&format!("=> \"{code}\"")) {
            continue;
        }
        if diagnostics.from_code(locale).is_none() {
            continue;
        }
        let mut shared = Shared { code: locale.clone(), common: common.clone(), app: app.clone(), message_catalogs: Arc::clone(&message_catalogs) };
        if let Some((common, app, _)) = found.get("pt").filter(|_| locale == "pt-br") {
            shared.common.extend(common.iter().cloned());
            shared.app.extend(app.iter().cloned());
        }
        out.insert(code.to_owned(), shared);
    }
    Ok(out)
}

/// The labels of the catalog at `path`, or `None` when there is none: a locale need not have both.
#[cfg(feature = "engine")]
fn catalog_text(path: Option<&Path>) -> Result<Option<String>, String> {
    let Some(path) = path else { return Ok(None) };
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(Some(text))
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
#[cfg(all(test, feature = "engine"))]
fn add_shared(catalogs: &mut BTreeMap<String, BTreeSet<String>>, shared: &BTreeMap<String, Shared>) {
    add_shared_reference(catalogs, shared, &BTreeSet::new());
}

#[cfg(feature = "engine")]
fn add_shared_reference(catalogs: &mut BTreeMap<String, BTreeSet<String>>, shared: &BTreeMap<String, Shared>, inventory: &BTreeSet<String>) {
    add_shared_reference_with(catalogs, shared, inventory, |code, key| legacy_i18n::translation(code, key).map(str::to_owned));
}

#[cfg(feature = "engine")]
fn add_shared_reference_with(
    catalogs: &mut BTreeMap<String, BTreeSet<String>>,
    shared: &BTreeMap<String, Shared>,
    inventory: &BTreeSet<String>,
    own: impl Fn(&str, &str) -> Option<String>,
) {
    let mut known: BTreeSet<String> = catalogs.values().flatten().cloned().collect();
    known.extend(shared.values().flat_map(|s| &s.app).cloned());
    known.extend(argument_help_keys());
    known.extend(inventory.iter().cloned());
    let diagnostic_keys = diagnostic_template_keys();
    for (language, rows) in shared {
        let message_chain = message_catalog_chain(&rows.code, &rows.message_catalogs);
        let has = |key: &str| rows.app.contains(key) || rows.common.contains(key);
        let covered = catalogs.entry(language.clone()).or_default();
        let legacy_keys = covered.clone();
        let lookup = |source: &str| {
            legacy_keys.contains(source).then(|| own(language, source)).flatten().or_else(|| {
                let (context, label) = source.rsplit_once('|').unwrap_or(("", source));
                message_chain.iter().find_map(|catalog| catalog.i18n.get(catalog.locale, context, label).map(str::to_owned))
            })
        };
        for key in &known {
            if diagnostic_keys.contains(key) {
                let selected = diagnostic_coverage_with(&message_chain, key, &lookup, covered.contains(key));
                if let Some(translated) = selected {
                    if translated {
                        covered.insert(key.clone());
                    } else {
                        covered.remove(key);
                    }
                }
            } else if has(key) || key.rsplit_once('|').is_some_and(|(_, label)| has(label)) {
                covered.insert(key.clone());
            }
        }
    }
}

#[cfg(feature = "engine")]
fn message_catalog_chain<'a>(code: &str, catalogs: &'a [MessageCatalog]) -> Vec<&'a MessageCatalog> {
    let mut codes = vec![code];
    if let Some((parent, region)) = code.rsplit_once('-')
        && ((region.len() == 2 && region.bytes().all(|byte| byte.is_ascii_alphabetic()))
            || (region.len() == 3 && region.bytes().all(|byte| byte.is_ascii_digit())))
        && catalogs.iter().any(|catalog| catalog.code.eq_ignore_ascii_case(parent))
    {
        codes.push(parent);
    }
    codes.into_iter().filter_map(|code| catalogs.iter().find(|catalog| catalog.code.eq_ignore_ascii_case(code))).collect()
}

#[cfg(feature = "engine")]
fn message_translation(chain: &[&MessageCatalog], source: &str) -> Option<String> {
    chain.iter().find_map(|catalog| {
        catalog.exact(source).or_else(|| {
            catalog.template(source, &|_, name, value| {
                Some(if matches!(name, "token" | "actual" | "expected") {
                    chain.iter().find_map(|catalog| catalog.exact(value)).unwrap_or_else(|| value.to_owned())
                } else {
                    value.to_owned()
                })
            })
        })
    })
}

#[cfg(feature = "engine")]
fn import_warning_key(key: &str) -> bool {
    matches!(
        key,
        "missing picture {target}"
            | "chart {target} has no supported plot and was skipped"
            | "a linked (not embedded) picture was skipped"
            | "XLSB module sheets were skipped."
            | "XLSB non-worksheet sheets were skipped."
            | "unsupported XLSB future-record and alternate-content blocks were skipped"
            | "Invalid XLSB merged ranges were skipped."
    )
}

#[cfg(feature = "engine")]
fn warning_coverage(chain: &[&MessageCatalog], key: &str, legacy: bool) -> Option<bool> {
    if let Some(exact) = chain.iter().find_map(|catalog| catalog.exact(key)) {
        return Some(exact != key);
    }
    if legacy {
        return Some(true);
    }
    message_translation(chain, key).map(|shown| shown != key)
}

/// One policy decision shared by isolated checks and final accounting. Matcher equality alone
/// cannot select a channel: fixed prefixes and equation plain-template fallback differ.
#[cfg(feature = "engine")]
fn diagnostic_coverage_with(chain: &[&MessageCatalog], key: &str, lookup: &impl Fn(&str) -> Option<String>, legacy: bool) -> Option<bool> {
    if matches!(
        key,
        "There's a problem with this formula:"
            | "a histogram, waterfall, treemap… chart without its chart part was skipped"
            | "grouped shapes are not supported and were skipped"
            | "an embedded object (diagram, OLE…) was skipped"
    ) {
        return chain.iter().find_map(|catalog| catalog.exact(key)).map(|shown| shown != key).or(legacy.then_some(true));
    }
    if import_warning_key(key) {
        return warning_coverage(chain, key, legacy);
    }
    let equation = equation_template_keys().contains(key) || equation_message_keys().contains(key);
    let resolve = |message: &str| concrete_translation(chain, message, lookup, equation);
    if key.contains('{') && diagnostic_template_keys().contains(key) && !equation_message_keys().contains(key) {
        return probe_translation(chain, key, resolve);
    }
    resolve(key).map(|shown| shown != key)
}

#[cfg(feature = "engine")]
fn concrete_translation(chain: &[&MessageCatalog], message: &str, lookup: &impl Fn(&str) -> Option<String>, equation: bool) -> Option<String> {
    if let Some(shown) = message_translation(chain, message) {
        return Some(shown);
    }
    let formatted = lookup(message).or_else(|| {
        fallback::format_error(message, lookup, |name, value, _| {
            Some(if matches!(name, "token" | "expected" | "actual") {
                chain.iter().find_map(|catalog| catalog.exact(value)).unwrap_or_else(|| value.to_owned())
            } else {
                value.to_owned()
            })
        })
    });
    if equation && formatted.as_deref().is_none_or(|shown| shown == message) {
        return fallback::format_ratex(message, |source, values| messages::fill(lookup(source).as_deref().unwrap_or(source), values)).or(formatted);
    }
    formatted
}

#[cfg(all(test, feature = "engine"))]
fn diagnostic_coverage(chain: &[&MessageCatalog], key: &str, legacy: bool) -> Option<bool> {
    diagnostic_coverage_with(
        chain,
        key,
        &|source| {
            (legacy && source == key)
                .then(|| format!("Legacy {source}"))
                .or_else(|| chain.iter().find_map(|catalog| catalog.i18n.get(catalog.locale, "", source).map(str::to_owned)))
        },
        legacy,
    )
}

#[cfg(all(test, feature = "engine"))]
fn diagnostic_translation_exists(chain: &[&MessageCatalog], key: &str) -> bool {
    diagnostic_coverage(chain, key, false).unwrap_or(false)
}

#[cfg(feature = "engine")]
const ALIGNEDAT: &str = "Too many math in a row: expected {expected}, but got {got}";
#[cfg(feature = "engine")]
const FORMULA_LIMIT: &str = "formula is longer than {limit} characters";
#[cfg(feature = "engine")]
const PREMISES: &str = "{command} needs {count} premise(s), but only {available} available";

#[cfg(feature = "engine")]
fn numeric_capture(template: &str, name: &str) -> bool {
    matches!(name, "n" | "count" | "available" | "limit" | "code") || (template == ALIGNEDAT && matches!(name, "expected" | "got"))
}

#[cfg(all(feature = "engine", test))]
fn dynamic_template_translated(chain: &[&MessageCatalog], template: &str) -> Option<bool> {
    probe_translation(chain, template, |message| message_translation(chain, message))
}

#[cfg(feature = "engine")]
fn probe_translation(chain: &[&MessageCatalog], template: &str, resolve: impl Fn(&str) -> Option<String>) -> Option<bool> {
    let mut probes = BTreeSet::new();
    if template == FORMULA_LIMIT {
        probes.insert(format!("formula is longer than {} characters", gridcraft_engine::formula::MAX_FORMULA_LEN));
    } else if template == PREMISES {
        let groups: &[(u64, &[&str])] = &[
            (1, &[r"\UnaryInfC", r"\UnaryInf", r"\UIC"]),
            (2, &[r"\BinaryInfC", r"\BinaryInf", r"\BIC"]),
            (3, &[r"\TrinaryInfC", r"\TrinaryInf", r"\TIC"]),
            (4, &[r"\QuaternaryInfC", r"\QuaternaryInf"]),
            (5, &[r"\QuinaryInfC", r"\QuinaryInf"]),
        ];
        for (count, commands) in groups {
            for command in *commands {
                for available in 0..*count {
                    probes.insert(format!("{command} needs {count} premise(s), but only {available} available"));
                }
            }
        }
    } else {
        let (_, slots) = fill_template_with_sample(template, 'a', None);
        for slot in 0..slots {
            let name = capture_name_at(template, slot).unwrap_or_default();
            if numeric_capture(template, name) || (template == "Invalid size: '{size}'" && name == "size") {
                let counts: Vec<u64> = if name == "code" {
                    vec![55_296, 1_114_112, 1_114_113, 268_435_455, u64::from(u32::MAX)]
                } else if template == ALIGNEDAT {
                    if name == "expected" { (1..=50).collect() } else { (2..=(gridcraft_engine::math::MAX_CELLS / 2) as u64).collect() }
                } else if template == PROOFTREE {
                    (0..=32).collect()
                } else {
                    (0..=1000).collect()
                };
                for count in counts {
                    probes.insert(fill_template_with_sample(template, 'a', Some((slot, count))).0);
                }
            }
        }
        if (0..slots).any(|slot| !numeric_capture(template, capture_name_at(template, slot).unwrap_or_default())) {
            for probe in ['a', 'b'] {
                probes.insert(fill_template_with_sample(template, probe, None).0);
            }
        }
    }
    // Explicit catalog exceptions are cheap to examine, including reachable values outside bounded probes.
    for source in chain.iter().flat_map(|catalog| catalog.message_sources()) {
        if let Some(values) = messages::unfill(template, source) {
            let concrete = values.iter().all(|(_, value)| !value.contains('{'));

            if concrete {
                probes.insert(source.clone());
            }
        }
    }
    probes.retain(|message| producer_message_is_possible(template, message));
    if probes.is_empty() {
        return Some(false);
    }
    let mut matched = false;
    let mut translated = true;
    for message in probes {
        let shown = resolve(&message);
        matched |= shown.is_some();
        translated &= shown.is_some_and(|shown| shown != message);
    }
    matched.then_some(translated)
}

#[cfg(feature = "engine")]
const PROOFTREE: &str = "prooftree ended with {count} proof stack item(s), expected 1";

#[cfg(feature = "engine")]
fn proof_stack_limit() -> u64 {
    ((gridcraft_engine::math::MAX_SOURCE_BYTES - r"\begin{prooftree}\end{prooftree}".len()) / r"\AXC0".len()) as u64
}

/// The producer displays numeric fields as decimal integers; raw size/argument strings are
/// deliberately excluded. This predicate governs both generated and concrete catalog probes.
#[cfg(feature = "engine")]
fn producer_message_is_possible(template: &str, message: &str) -> bool {
    let Some(values) = messages::unfill(template, message) else { return false };
    let number = |name: &str| {
        values.iter().find(|(key, _)| *key == name).and_then(|(_, value)| value.parse::<u64>().ok().filter(|number| number.to_string() == *value))
    };
    if values.iter().any(|(name, _)| numeric_capture(template, name) && number(name).is_none()) {
        return false;
    }
    match template {
        ALIGNEDAT => {
            matches!((number("expected"),number("got")),(Some(expected),Some(got)) if (1..=50).contains(&expected) && got>expected && got <= (gridcraft_engine::math::MAX_CELLS / 2) as u64)
        }
        FORMULA_LIMIT => number("limit") == Some(gridcraft_engine::formula::MAX_FORMULA_LEN as u64),
        // Every pushed item requires at least a shortest axiom (`\AXC0`, five bytes).
        // Unlike the bounded sample (0..=32), concrete exceptions can reach this source cap.
        PROOFTREE => number("count").is_some_and(|count| count != 1 && count <= proof_stack_limit()),
        PREMISES => {
            let command = values.iter().find(|(name, _)| *name == "command").map(|(_, value)| *value);
            let arity = match command {
                Some(r"\UnaryInfC" | r"\UnaryInf" | r"\UIC") => Some(1),
                Some(r"\BinaryInfC" | r"\BinaryInf" | r"\BIC") => Some(2),
                Some(r"\TrinaryInfC" | r"\TrinaryInf" | r"\TIC") => Some(3),
                Some(r"\QuaternaryInfC" | r"\QuaternaryInf") => Some(4),
                Some(r"\QuinaryInfC" | r"\QuinaryInf") => Some(5),
                _ => None,
            };
            arity.is_some_and(|arity| number("count") == Some(arity) && number("available").is_some_and(|available| available < arity))
        }
        r"\@char with invalid code point {code}" => {
            number("code").and_then(|code| u32::try_from(code).ok()).is_some_and(|code| char::from_u32(code).is_none())
        }
        r"\@char has non-numeric argument {argument}" => {
            values.iter().find(|(name, _)| *name == "argument").is_some_and(|(_, argument)| argument.parse::<u32>().is_err())
        }
        _ => true,
    }
}

#[cfg(feature = "engine")]
fn fill_template_with_sample(template: &str, probe: char, numeric_slot: Option<(usize, u64)>) -> (String, usize) {
    let mut filled = String::with_capacity(template.len());
    let mut values = BTreeMap::new();
    let mut rest = template;
    let legacy_braces = template.contains("{{") && equation_template_keys().contains(template);
    while !rest.is_empty() {
        if !legacy_braces && let Some((literal, tail)) = rest.strip_prefix("{{").and_then(|after| after.split_once("}}")) {
            filled.push_str("{{");
            filled.push_str(literal);
            filled.push_str("}}");
            rest = tail;
            continue;
        }
        let Some((before, after)) = rest.split_once('{') else {
            filled.push_str(rest);
            break;
        };
        filled.push_str(before);
        if !legacy_braces
            && let Some(after_open_brace) = after.strip_prefix('{')
            && let Some((literal, tail)) = after_open_brace.split_once("}}")
        {
            filled.push_str("{{");
            filled.push_str(literal);
            filled.push_str("}}");
            rest = tail;
            continue;
        }
        match after.split_once('}').filter(|(name, _)| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'_')) {
            Some((name, tail)) => {
                let index = values.len();
                let sample = values.entry(name).or_insert_with(|| {
                    if let Some((_, value)) = numeric_slot.filter(|(slot, _)| *slot == index) {
                        value.to_string()
                    } else if template == ALIGNEDAT && name == "expected" {
                        "1".to_owned()
                    } else if template == ALIGNEDAT && name == "got" {
                        numeric_slot
                            .filter(|(slot, _)| capture_name_at(template, *slot) == Some("expected"))
                            .map_or_else(|| "2".to_owned(), |(_, expected)| expected.saturating_add(1).to_string())
                    } else if numeric_capture(template, name) {
                        "1".to_owned()
                    } else if template == "Undefined control sequence: {name}" && name == "name" {
                        format!("\\gridcraft{probe}")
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
    (filled, values.len())
}

#[cfg(feature = "engine")]
fn capture_name_at(template: &str, wanted: usize) -> Option<&str> {
    let mut rest = template;
    let mut index = 0;
    let mut seen = BTreeSet::new();
    while let Some((_, after)) = rest.split_once('{') {
        let (name, tail) = after.split_once('}')?;
        if !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'_') && seen.insert(name) {
            if index == wanted {
                return Some(name);
            }
            index += 1;
            rest = tail;
        } else {
            rest = after;
        }
    }
    None
}

#[cfg(feature = "engine")]
fn error_template_keys() -> &'static BTreeSet<String> {
    static KEYS: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| fallback::TEMPLATES.iter().map(|key| (*key).to_owned()).collect())
}

#[cfg(feature = "engine")]
fn diagnostic_template_keys() -> BTreeSet<String> {
    let mut keys = error_template_keys().clone();
    keys.extend(equation_template_keys().iter().cloned());
    keys.extend(equation_message_keys().iter().cloned());
    keys.insert("unexpected end of formula".to_owned());
    keys.insert("Select a chart first.".to_owned());
    keys.insert("missing `area` (rows|columns|values|filters)".to_owned());
    keys.insert("The formula is empty.".to_owned());
    keys.insert("The workbook is protected and cannot be changed.".to_owned());
    keys.insert("missing picture {target}".to_owned());
    keys.insert("chart {target} has no supported plot and was skipped".to_owned());
    keys.insert("a linked (not embedded) picture was skipped".to_owned());
    keys.insert("XLSB module sheets were skipped.".to_owned());
    keys.insert("XLSB non-worksheet sheets were skipped.".to_owned());
    keys.insert("unsupported XLSB future-record and alternate-content blocks were skipped".to_owned());
    keys.insert("Invalid XLSB merged ranges were skipped.".to_owned());
    keys.insert("XLSB module sheets were skipped.".to_owned());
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

#[cfg(feature = "engine")]
fn equation_template_keys() -> &'static BTreeSet<String> {
    static KEYS: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| fallback::RATEX_TEMPLATES.iter().map(|key| (*key).to_owned()).collect())
}

#[cfg(feature = "engine")]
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
    use std::{env, path::PathBuf};

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new(tag: &str) -> Self {
            Self::create(env::temp_dir(), tag)
        }

        #[cfg(feature = "engine")]
        fn relative(tag: &str) -> Self {
            Self::create(PathBuf::from("../target"), tag)
        }

        fn create(parent: PathBuf, tag: &str) -> Self {
            std::fs::create_dir_all(&parent).unwrap_or_else(|error| panic!("{}: {error}", parent.display()));
            for attempt in 0..10_000 {
                let path = parent.join(format!("gridcraft-i18n-{tag}-{}-{attempt}", std::process::id()));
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

    impl AsRef<Path> for TestRoot {
        fn as_ref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(feature = "engine")]
    fn fixture(rows: &craft_i18n::Embedded) -> MessageCatalog {
        let [(code, common, app)] = rows else { panic!("expected a single locale") };
        let catalog = MessageCatalog::new(code, common, app).unwrap();
        assert!(catalog.i18n.check_all().is_empty(), "invalid fixture: {:?}", catalog.i18n.check_all());
        catalog
    }

    #[cfg(feature = "engine")]
    fn final_coverage(code: &str, rows: &str, key: &str, legacy: bool) -> (bool, String) {
        final_coverage_parts(code, "", rows, key, legacy)
    }

    #[cfg(feature = "engine")]
    fn final_coverage_parts(code: &str, common: &str, rows: &str, key: &str, legacy: bool) -> (bool, String) {
        let catalog = MessageCatalog::new(code, common, rows).unwrap();
        assert!(catalog.i18n.check_all().is_empty(), "{:?}", catalog.i18n.check_all());
        let shared = Shared { code: code.into(), common: tsv_keys(common), app: tsv_keys(rows), message_catalogs: Arc::new(vec![catalog]) };
        let mut catalogs = BTreeMap::from([(code.to_owned(), if legacy { BTreeSet::from([key.to_owned()]) } else { BTreeSet::new() })]);
        let inventory = BTreeSet::from([key.to_owned()]);
        add_shared_reference_with(&mut catalogs, &BTreeMap::from([(code.to_owned(), shared)]), &inventory, |_, source| {
            (legacy && source == key).then(|| format!("Legacy {source}"))
        });
        (catalogs[code].contains(key), render(&catalogs, &inventory))
    }

    #[cfg(feature = "engine")]
    #[test]
    fn recheck_n01_prefix_policy_reaches_final_accounting() {
        for (key, rows) in [
            ("grouped shapes are not supported and were skipped", "@msg\tgrouped {rest}\tGrouped translation {rest}\n"),
            ("There's a problem with this formula:", "@msg\tThere's a problem with {subject}:\tFormula translation {subject}:\n"),
            (
                "a histogram, waterfall, treemap… chart without its chart part was skipped",
                "@msg\ta histogram, {rest}\tHistogram translation {rest}\n",
            ),
            ("an embedded object (diagram, OLE…) was skipped", "@msg\tan embedded {rest}\tObject translation {rest}\n"),
        ] {
            let (covered, report) = final_coverage("hi", rows, key, false);
            assert!(!covered, "{key}: {report}");
            assert!(report.contains(&format!("      {key:?}")));
            assert!(final_coverage("hi", rows, key, true).0);
            let exact = format!("@msg\t{key}\tExact prefix\n{rows}");
            assert!(final_coverage("hi", &exact, key, false).0);
            let identity = format!("@msg\t{key}\t{key}\n{rows}");
            assert!(!final_coverage("hi", &identity, key, true).0);
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn recheck_n02_equation_plain_fallback_reaches_final_accounting() {
        let key = "Invalid color: '{color}'";
        let rows = "\tInvalid color: '{color}'\tCouleur invalide '{color}'\n";
        let actual = gridcraft_engine::math::layout(r"\color{zz!}{x}").unwrap_err().to_string();
        assert_eq!(actual, "Invalid color: 'zz!'");
        let catalog = MessageCatalog::new("hi", "", rows).unwrap();
        assert_eq!(message_translation(&[&catalog], &actual), None, "raw message channel has no plain-template fallback");
        let (covered, report) = final_coverage("hi", rows, key, false);
        assert!(covered, "{report}");
        assert!(!report.contains(&format!("      {key:?}")));
        let identity = format!("@msg\tInvalid color: '{{color}}'\tInvalid color: '{{color}}'\n{rows}");
        assert!(!final_coverage("hi", &identity, key, false).0);
        assert!(!final_coverage("hi", "\tInvalid color: '{color}'\tInvalid color: '{color}'\n", key, false).0);
    }

    #[cfg(feature = "engine")]
    #[test]
    fn equation_plain_fallback_keeps_parent_message_and_identity_priorities() {
        let key = "Invalid color: '{color}'";
        let translated_plain = "\tInvalid color: '{color}'\tPlain '{color}'\n";
        let translated_message = "@msg\tInvalid color: '{color}'\tMessage '{color}'\n";
        let identity_message = "@msg\tInvalid color: '{color}'\tInvalid color: '{color}'\n";
        for (regional, parent, legacy, expected) in [
            (translated_plain, translated_message, false, true),
            (translated_message, translated_plain, false, true),
            (identity_message, translated_plain, false, false),
            (translated_plain, identity_message, false, false),
            ("", "", true, true),
            ("", "", false, false),
            ("\tInvalid color: '{color}'\tInvalid color: '{color}'\n", translated_plain, false, false),
        ] {
            let catalogs = vec![MessageCatalog::new("pt-br", "", regional).unwrap(), MessageCatalog::new("pt", "", parent).unwrap()];
            for catalog in &catalogs {
                assert!(catalog.i18n.check_all().is_empty());
            }
            let shared = Shared { code: "pt-br".into(), common: BTreeSet::new(), app: tsv_keys(regional), message_catalogs: Arc::new(catalogs) };
            let mut covered = BTreeMap::from([("pt-br".into(), if legacy { BTreeSet::from([key.to_owned()]) } else { BTreeSet::new() })]);
            let inventory = BTreeSet::from([key.to_owned()]);
            add_shared_reference(&mut covered, &BTreeMap::from([("pt-br".into(), shared)]), &inventory);
            assert_eq!(covered["pt-br"].contains(key), expected, "{regional:?}, {parent:?}");
            assert_eq!(render(&covered, &inventory).contains(&format!("      {key:?}")), !expected);
        }
        // Both runtime template registries support plain rows; arbitrary dynamic channels do not.
        assert!(final_coverage("hi", "\tno sheet named `{sheet}`\tFeuille `{sheet}`\n", "no sheet named `{sheet}`", false).0);
    }

    #[cfg(feature = "engine")]
    #[test]
    fn r2_plain_error_templates_reach_final_accounting() {
        for key in fallback::TEMPLATES.iter().map(|key| (*key).to_owned()) {
            let rows = format!("\t{key}\tHI {key}\n");
            let (covered, report) = final_coverage("hi", &rows, &key, false);
            assert!(covered, "{key}: {report}");
            assert!(!report.contains(&format!("      {key:?}")));
        }
        // A dynamic string outside both registries is not a supported plain-template channel.
        assert!(!diagnostic_translation_exists(
            &[&MessageCatalog::new("hi", "", "\tunsupported {thing}\tHI {thing}\n").unwrap()],
            "unsupported item"
        ));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn r2_plain_error_fallback_preserves_message_and_locale_priorities() {
        let key = "no sheet named `{sheet}`";
        let plain = "\tno sheet named `{sheet}`\tHI sheet absent `{sheet}`\n";
        let message = "@msg\tno sheet named `{sheet}`\tHI sheet absent `{sheet}`\n";
        let identity = "@msg\tno sheet named `{sheet}`\tno sheet named `{sheet}`\n";
        let exact_identity = "\tno sheet named `Ghost`\tno sheet named `Ghost`\n";
        for (common, app, parent, legacy, expected) in [
            ("", plain.to_owned(), "", false, true),
            (plain, "\tNovel label\tHI label\n".to_owned(), "", false, true),
            ("", message.to_owned(), "", false, true),
            ("", format!("{plain}{exact_identity}"), "", false, false),
            ("", format!("{plain}{identity}"), "", false, false),
            ("", plain.to_owned(), message, false, true),
            ("", message.to_owned(), plain, false, true),
            ("", plain.to_owned(), identity, false, false),
            ("", identity.to_owned(), plain, false, false),
            ("", String::new(), plain, false, true),
            ("", plain.to_owned(), "", true, true),
            ("", "\tno sheet named `{sheet}`\tno sheet named `{sheet}`\n".to_owned(), "", true, true),
            ("", format!("{plain}{identity}"), "", true, false),
            ("", String::new(), "", false, false),
        ] {
            let mut owned = Vec::new();
            if !common.is_empty() || !app.is_empty() {
                owned.push(MessageCatalog::new("pt-br", common, &app).unwrap());
            }
            if !parent.is_empty() {
                owned.push(MessageCatalog::new("pt", "", parent).unwrap());
            }
            for catalog in &owned {
                assert!(catalog.i18n.check_all().is_empty(), "{:?}", catalog.i18n.check_all());
            }
            let shared = Shared { code: "pt-br".into(), common: tsv_keys(common), app: tsv_keys(&app), message_catalogs: Arc::new(owned) };
            let mut covered = BTreeMap::from([("pt-br".into(), if legacy { BTreeSet::from([key.to_owned()]) } else { BTreeSet::new() })]);
            let inventory = BTreeSet::from([key.to_owned()]);
            add_shared_reference_with(&mut covered, &BTreeMap::from([("pt-br".into(), shared)]), &inventory, |_, source| {
                (legacy && source == key).then(|| format!("Legacy {source}"))
            });
            assert_eq!(covered["pt-br"].contains(key), expected, "{common:?} {app:?} {parent:?}");
            assert_eq!(render(&covered, &inventory).contains(&format!("      {key:?}")), !expected);
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn generic_plain_fallback_covers_fixed_and_specific_diagnostics() {
        let fixed = gridcraft_engine::formula::parse("=1+").unwrap_err().to_string();
        let specific = gridcraft_engine::formula::parse("=~").unwrap_err().to_string();
        assert_eq!(fixed, "unexpected end of formula");
        assert_eq!(specific, "unexpected character `~`");
        let key = "unexpected character `{character}`";
        let rows = "\tunexpected {token}\tHI {token}\n";
        for (common, app) in [("", rows), (rows, "# Offered app\n")] {
            let catalog = MessageCatalog::new("hi", common, app).unwrap();
            assert!(catalog.i18n.check_all().is_empty());
            let shared = Shared { code: "hi".into(), common: tsv_keys(common), app: tsv_keys(app), message_catalogs: Arc::new(vec![catalog]) };
            let inventory = BTreeSet::from([fixed.clone(), key.to_owned(), "unexpected {token}".to_owned()]);
            let mut covered = BTreeMap::from([("hi".into(), BTreeSet::new())]);
            add_shared_reference(&mut covered, &BTreeMap::from([("hi".into(), shared)]), &inventory);
            let report = render(&covered, &inventory);
            assert!(inventory.is_subset(&covered["hi"]), "{report}");
            assert!(report.contains("hi: 0 missing"), "{report}");
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn registered_plain_intersections_use_final_accounting() {
        for (candidate, _, translated) in fallback_cases::CASES {
            for (key, _, _) in fallback_cases::CASES
                .iter()
                .copied()
                .chain([("unexpected end of formula", "unexpected end of formula", ""), ("Select a chart first.", "Select a chart first.", "")])
            {
                let rows = format!("\t{candidate}\t{translated}\n");
                for (common, app) in [("", rows.as_str()), (rows.as_str(), "# Offered app\n")] {
                    let (covered, report) = final_coverage_parts("hi", common, app, key, false);
                    assert_eq!(covered, fallback_cases::covers(candidate, key), "row={candidate}, key={key}: {report}");
                }
            }
        }
        for rows in [
            "\tunexpected character `{character}`\tunexpected character `{character}`\n\tunexpected {token}\tHI {token}\n",
            "\tunexpected {token}\tHI {token}\n\tunexpected character `~`\tunexpected character `~`\n",
        ] {
            assert!(!final_coverage("hi", rows, "unexpected character `{character}`", false).0);
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn concrete_formatter_order_identity_and_literal_captures() {
        let generic = "\tunexpected {token}\tHI {token}\n";
        let specific = "\tunexpected character `{character}`\tSPEC `{character}`\n";
        for (rows, input, expected) in [
            (format!("{generic}{specific}"), "unexpected character `~`", Some("SPEC `~`")),
            (format!("{generic}{specific}"), "unexpected character `x`y`", Some("HI character `x`y`")),
            ("\tno sheet named `{sheet}`\tHI sheet `{sheet}`\n".to_owned(), "no sheet named `x`y`", None),
            (
                "\tno sheet named `{sheet}`\tHI sheet `{sheet}`\n".to_owned(),
                r"no sheet named `日本{token}|x\path`",
                Some(r"HI sheet `日本{token}|x\path`"),
            ),
            ("\tunsupported {thing}\tHI {thing}\n".to_owned(), "unsupported thing", None),
            (String::new(), "unexpected end of formula", None),
        ] {
            let catalog = MessageCatalog::new("hi", "", &rows).unwrap();
            assert!(catalog.i18n.check_all().is_empty());
            let lookup = |key: &str| catalog.i18n.get(catalog.locale, "", key).map(str::to_owned);
            assert_eq!(concrete_translation(&[&catalog], input, &lookup, false).as_deref(), expected, "{input}");
        }
        let rows = "@msg\tunexpected {token}\tEXT {token}\n\tunexpected character `{character}`\tunexpected character `{character}`\n".to_owned();
        assert!(final_coverage("hi", &rows, "unexpected character `{character}`", false).0);
        let rows = format!("@msg\tunexpected {{token}}\tunexpected {{token}}\n{specific}");
        assert!(!final_coverage("hi", &rows, "unexpected character `{character}`", false).0);
    }

    #[cfg(feature = "engine")]
    #[test]
    fn formatter_order_precedes_locale_order_across_different_plain_shapes() {
        let key = "unexpected character `{character}`";
        for (parent_translation, expected, covered_expected) in
            [(key, "unexpected character `~`", false), ("PARENT `{character}`", "PARENT `~`", true)]
        {
            let regional = "\tunexpected {token}\tREGION {token}\n";
            let parent = format!("\t{key}\t{parent_translation}\n");
            let owned = vec![MessageCatalog::new("pt-br", "", regional).unwrap(), MessageCatalog::new("pt", "", &parent).unwrap()];
            for catalog in &owned {
                assert!(catalog.i18n.check_all().is_empty());
            }
            let chain = message_catalog_chain("pt-br", &owned);
            let lookup = |source: &str| chain.iter().find_map(|catalog| catalog.i18n.get(catalog.locale, "", source).map(str::to_owned));
            assert_eq!(concrete_translation(&chain, "unexpected character `~`", &lookup, false).as_deref(), Some(expected));
            let shared = Shared { code: "pt-br".into(), common: BTreeSet::new(), app: tsv_keys(regional), message_catalogs: Arc::new(owned) };
            let mut covered = BTreeMap::from([("pt".into(), BTreeSet::new())]);
            let inventory = BTreeSet::from([key.to_owned()]);
            add_shared_reference(&mut covered, &BTreeMap::from([("pt".into(), shared)]), &inventory);
            assert_eq!(covered["pt"].contains(key), covered_expected);
            assert_eq!(render(&covered, &inventory).contains(&format!("      {key:?}")), !covered_expected);
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn recheck_n03_impossible_and_noncanonical_counts_do_not_reduce_coverage() {
        let key = "prooftree ended with {count} proof stack item(s), expected 1";
        assert!(gridcraft_engine::math::layout(r"\begin{prooftree}\AxiomC{A}\end{prooftree}").is_ok());
        assert_eq!(
            gridcraft_engine::math::layout(r"\begin{prooftree}\AxiomC{A}\AxiomC{B}\end{prooftree}").unwrap_err().to_string(),
            "prooftree ended with 2 proof stack item(s), expected 1"
        );
        for (count, covered) in [("1", true), ("2", false), ("02", true)] {
            let message = format!("prooftree ended with {count} proof stack item(s), expected 1");
            let rows = format!("@msg\t{key}\tPile {{count}}\n@msg\t{message}\t{message}\n");
            assert_eq!(final_coverage("hi", &rows, key, false).0, covered, "{message}");
        }
        for (expected, got, covered) in
            [("01", "7", true), ("1", "07", true), ("+1", "7", true), ("1", "7", false), ("2", "3", false), ("2", "2", true)]
        {
            let message = format!("Too many math in a row: expected {expected}, but got {got}");
            let rows = format!("@msg\t{ALIGNEDAT}\tExpected {{expected}}, received {{got}}\n@msg\t{message}\t{message}\n");
            assert_eq!(final_coverage("hi", &rows, ALIGNEDAT, false).0, covered, "{message}");
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn recheck_n04_brace_shaped_ratex_keys_have_concrete_probes() {
        let key = r"Mismatch: \begin{{begin}} matched by \end{{end}}";
        let message = gridcraft_engine::math::layout(r"\begin{matrix}x\end{pmatrix}").unwrap_err().to_string();
        assert_eq!(message, r"Mismatch: \begin{matrix} matched by \end{pmatrix}");
        let rows = "@msg\tMismatch: \\\\begin{{{begin}}} matched by \\\\end{{{end}}}\tIncompatible : {{{begin}}} et {{{end}}}\n";
        let catalog = MessageCatalog::new("hi", "", rows).unwrap();
        assert!(catalog.i18n.check_all().is_empty(), "{:?}", catalog.i18n.check_all());
        assert_eq!(message_translation(&[&catalog], &message).as_deref(), Some("Incompatible : {matrix} et {pmatrix}"));
        let (covered, report) = final_coverage("hi", rows, key, false);
        assert!(covered, "{report}");
        let (probe, slots) = fill_template_with_sample(key, 'a', None);
        assert_eq!(slots, 2);
        assert_ne!(probe, key);
    }

    #[cfg(feature = "engine")]
    #[test]
    fn producer_domains_filter_catalog_exceptions_for_every_special_branch() {
        let max = proof_stack_limit();
        for count in [0, 2, 33, max] {
            let source = format!(r"\begin{{prooftree}}{}\end{{prooftree}}", r"\AXC0".repeat(count as usize));
            let message = format!("prooftree ended with {count} proof stack item(s), expected 1");
            assert_eq!(gridcraft_engine::math::layout(&source).unwrap_err().to_string(), message);
            let rows = format!("@msg\t{PROOFTREE}\tPile {{count}}\n@msg\t{message}\t{message}\n");
            assert!(!final_coverage("hi", &rows, PROOFTREE, false).0, "{count}");
        }
        let message = format!("prooftree ended with {} proof stack item(s), expected 1", max + 1);
        assert!(final_coverage("hi", &format!("@msg\t{PROOFTREE}\tPile {{count}}\n@msg\t{message}\t{message}\n"), PROOFTREE, false).0);
        for (template, translated, possible, impossible) in [
            (
                FORMULA_LIMIT,
                "Longue {limit}",
                format!("formula is longer than {} characters", gridcraft_engine::formula::MAX_FORMULA_LEN),
                "formula is longer than 01 characters".into(),
            ),
            (
                PREMISES,
                "{command} exige {count}, disponible {available}",
                r"\BIC needs 2 premise(s), but only 1 available".into(),
                r"\BIC needs 2 premise(s), but only 2 available".into(),
            ),
            (
                r"\@char with invalid code point {code}",
                "Code invalide {code}",
                r"\@char with invalid code point 268435455".into(),
                r"\@char with invalid code point 65".into(),
            ),
            (
                r"\@char has non-numeric argument {argument}",
                "Non numérique {argument}",
                r"\@char has non-numeric argument zz".into(),
                r"\@char has non-numeric argument 65".into(),
            ),
        ] {
            for (exception, expected) in [(possible, false), (impossible, true)] {
                let rows = format!("@msg\t{template}\t{translated}\n@msg\t{exception}\t{exception}\n").replace('\\', "\\\\");
                assert_eq!(final_coverage("hi", &rows, template, false).0, expected, "{exception}");
            }
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn all_registered_dynamic_templates_produce_concrete_samples() {
        for key in equation_template_keys()
            .iter()
            .chain(diagnostic_template_keys().iter().filter(|key| key.contains('{') && !equation_message_keys().contains(*key)))
        {
            let (sample, slots) = fill_template_with_sample(key, 'a', None);
            assert!(slots > 0, "dynamic template silently became fixed: {key}");
            assert_ne!(sample, *key);
            assert!(messages::unfill(key, &sample).is_some(), "{key}: {sample}");
        }
        let (literal, slots) = fill_template_with_sample("literal {{name}}", 'a', None);
        assert_eq!((literal.as_str(), slots), ("literal {{name}}", 0));
        let (sample, slots) = fill_template_with_sample(r"Expected argument to \begin{{name}}", 'a', None);
        assert_eq!(slots, 1);
        assert!(sample.starts_with(r"Expected argument to \begin{__gridcraft_report_probe_"));
        let rows = "@msg\tExpected argument to \\\\begin{{{name}}}\tArgument requis {{{name}}}\n";
        assert!(final_coverage("hi", rows, r"Expected argument to \begin{{name}}", false).0);
    }

    #[test]
    fn inventory_covers_literal_calls_and_translated_dialog_field_tables() {
        let inventory = inventory_keys(include_str!("../../crates/ui-egui/src/i18n/keys.rs")).unwrap();
        let mut pending = vec![crate::root().join("crates/ui-egui/src")];
        let mut missing = BTreeSet::new();
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if path.file_name().unwrap() != "i18n" {
                        pending.push(path);
                    }
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") || path.file_name().unwrap() == "i18n.rs" {
                    continue;
                }
                let source = std::fs::read_to_string(&path).unwrap();
                let source = source.split("#[cfg(test)]").next().unwrap();
                for (key, start, _) in literals(source) {
                    let before = source.get(..start).unwrap().trim_end();
                    let direct = [".tr(", ".tr_owned(", ".tr_fill(", ".tr_tab(", ".tr_tab_owned("].iter().any(|call| before.ends_with(call));
                    let table = before.ends_with("label:") && path.to_string_lossy().contains("dialogs");
                    if (direct || table) && !inventory.contains(&key) {
                        missing.insert((path.clone(), key));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "production translation keys missing from inventory: {missing:?}");
    }

    #[cfg(feature = "engine")]
    #[test]
    fn numeric_slots_text_domains_and_quoted_identity_follow_runtime_matching() {
        let numeric_only = fixture(messages::TEXT_ONLY_CATALOG);
        let source = gridcraft_engine::math::layout(r"\missing").unwrap_err().to_string();
        assert!(source.contains("Undefined control sequence"));
        assert_eq!(message_translation(&[&numeric_only], r"Undefined control sequence: \missing"), None);
        assert!(!diagnostic_translation_exists(&[&numeric_only], "Undefined control sequence: {name}"));
        let regional = fixture(&[("pt-br", "", "@msgplural\tInvalid size: '{n}'|Invalid size: '{n}'\tInvalid size: '{n}'|Invalid size: '{n}'\n")]);
        let parent = fixture(&[("pt", "", "@msg\tInvalid size: '{size}'\tParent '{size}'\n")]);
        let chain = [&regional, &parent];
        assert_eq!(message_translation(&chain, "Invalid size: '3'").as_deref(), Some("Invalid size: '3'"));
        assert_eq!(message_translation(&chain, "Invalid size: 'abc'").as_deref(), Some("Parent 'abc'"));
        assert!(!diagnostic_translation_exists(&chain, "Invalid size: '{size}'"));
        let warning = fixture(&[("hi", "", "@msg\ta linked {rest}\tLinked translation {rest}\n")]);
        assert!(diagnostic_translation_exists(&[&warning], "a linked (not embedded) picture was skipped"));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn alignedat_second_numeric_slot_and_reachable_exceptions_are_checked() {
        let error = gridcraft_engine::math::layout(r"\begin{alignedat}{1}a&b&c&d&e&f&g&h&i&j&k&l&m&n\end{alignedat}").unwrap_err().to_string();
        assert_eq!(error, "Too many math in a row: expected 1, but got 7");
        for (expected, got, covered) in [(1, 7, false), (2, 3, false), (2, 2, true)] {
            let message = format!("Too many math in a row: expected {expected}, but got {got}");
            let rows = format!(
                "@msg\t{message}\t{message}\n@msg\tToo many math in a row: expected {{expected}}, but got {{got}}\tExpected {{expected}}, received {{got}}\n"
            );
            let catalog = MessageCatalog::new("fr", "", &rows).unwrap();
            assert!(catalog.i18n.check_all().is_empty());
            assert_eq!(diagnostic_translation_exists(&[&catalog], ALIGNEDAT), covered, "{message}");
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn codepoint_catalog_exceptions_obey_the_u32_scalar_producer_contract() {
        for (code, covered) in [(65u64, true), (1_114_114, false), (4_294_967_296, true)] {
            let message = format!(r"\@char with invalid code point {code}");
            let escaped = message.replace('\\', r"\\");
            let rows = format!("@msg\t{escaped}\t{escaped}\n@msg\t\\\\@char with invalid code point {{code}}\tInvalid point {{code}}\n");
            let catalog = MessageCatalog::new("fr", "", &rows).unwrap();
            assert!(catalog.i18n.check_all().is_empty());
            assert_eq!(diagnostic_translation_exists(&[&catalog], r"\@char with invalid code point {code}"), covered, "{code}");
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn import_warning_channels_keep_full_exact_and_template_keys_distinct() {
        let rows = "\tmissing picture {target}\tImage {target}\n@msg\tmissing picture logo.png\tSpecific logo image\n@msg\ta linked {rest}\tLinked {rest}\n\tchart {target} has no supported plot and was skipped\tChart {target} skipped\nPage Layout\tOrientation\tPage direction\n";
        let catalog = MessageCatalog::new("fr", "", rows).unwrap();
        assert!(catalog.i18n.check_all().is_empty());
        let chain = [&catalog];
        assert!(diagnostic_translation_exists(&chain, "missing picture {target}"));
        assert!(diagnostic_translation_exists(&chain, "missing picture logo.png"));
        assert!(diagnostic_translation_exists(&chain, "chart {target} has no supported plot and was skipped"));
        assert!(diagnostic_translation_exists(&chain, "a linked (not embedded) picture was skipped"));
        assert!(!diagnostic_translation_exists(&chain, "unknown import warning"));
        let exact_only = fixture(&[("fr", "", "@msg\tmissing picture logo.png\tSpecific logo image\n")]);
        assert!(!diagnostic_translation_exists(&[&exact_only], "missing picture {target}"));
        let identity = fixture(&[("fr", "", "@msg\tmissing picture logo.png\tmissing picture logo.png\n")]);
        assert!(!warning_coverage(&[&identity], "missing picture logo.png", true).unwrap());
        let generic_identity = fixture(&[("fr", "", "@msg\ta linked {rest}\ta linked {rest}\n")]);
        assert_eq!(warning_coverage(&[&generic_identity], "a linked (not embedded) picture was skipped", true), Some(true));
        let shared = Shared { code: "fr".into(), common: BTreeSet::new(), app: tsv_keys(rows), message_catalogs: Arc::new(vec![catalog]) };
        let inventory = BTreeSet::from(["Page Layout|Orientation".to_owned()]);
        let mut catalogs = BTreeMap::new();
        add_shared_reference(&mut catalogs, &BTreeMap::from([("fr".into(), shared)]), &inventory);
        assert!(catalogs["fr"].contains("Page Layout|Orientation"));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn inventory_common_rows_and_legacy_identity_use_final_accounting() {
        let key = "This function takes no arguments.";
        let common = format!("\t{key}\tNo arguments translated\n");
        let app = "\tUnused\tTranslated\n@msg\tDouble superscript\tDouble superscript\n";
        let catalog = MessageCatalog::new("fr", &common, app).unwrap();
        assert!(catalog.i18n.check_all().is_empty());
        let shared = Shared { code: "fr".into(), common: tsv_keys(&common), app: tsv_keys(app), message_catalogs: Arc::new(vec![catalog]) };
        let legacy = catalog_keys(include_str!("../../crates/ui-egui/src/i18n/fr.rs"));
        assert!(legacy.contains("Double superscript"));
        let mut catalogs = BTreeMap::from([("fr".to_owned(), legacy)]);
        let inventory = BTreeSet::from([key.to_owned(), "Double superscript".to_owned()]);
        add_shared_reference(&mut catalogs, &BTreeMap::from([("fr".to_owned(), shared)]), &inventory);
        assert!(catalogs["fr"].contains(key));
        assert!(!catalogs["fr"].contains("Double superscript"));
        let rendered = render(&catalogs, &inventory);
        assert!(rendered.contains("Double superscript"));
        assert!(!rendered.contains(&format!("      {key:?}")));
    }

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
        let rows = |common: &str, app: &str| Shared {
            code: "hi".to_owned(),
            common: tsv_keys(common),
            app: tsv_keys(app),
            message_catalogs: Arc::new(Vec::new()),
        };
        let key = |k: &str| k.to_owned();
        let mut catalogs =
            BTreeMap::from([("de".to_owned(), BTreeSet::from([key("Paste"), key("Sort|Column"), key("Top\nAlign"), key("Undo"), key("\\tag")]))]);
        let hi = rows("# note\n\tColumn\tx\n\tElsewhere\tx\n@id\tUndo\tx\n", "\tTop\\nAlign\tx\nTab\tInsert\tx\n\tUndo\t\n\t\\\\tag\tx\n");
        add_shared(&mut catalogs, &BTreeMap::from([("hi".to_owned(), hi)]));
        assert_eq!(catalogs["hi"], BTreeSet::from([key("Sort|Column"), key("Tab|Insert"), key("Top\nAlign"), key("\\tag")]));
        let report = render(&catalogs, &BTreeSet::new());
        assert!(report.contains("  hi: 2 missing\n      \"Paste\"\n      \"Undo\"\n"), "{report}");
        assert!(report.contains("  de: 1 missing\n      \"Tab|Insert\"\n"), "{report}");
    }

    #[cfg(feature = "engine")]
    #[test]
    fn diagnostic_coverage_uses_only_runtime_message_templates() {
        let catalogs: &craft_i18n::Embedded = &[("fr", "", "@msg\tunexpected {token}\tInattendu {token}\n")];
        let (i18n, problems) = I18n::new(catalogs, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let message_catalogs = [fixture(catalogs)];
        let chain = message_catalog_chain("fr", &message_catalogs);
        assert!(diagnostic_template_keys().contains("unexpected {token}"));
        assert!(diagnostic_translation_exists(&chain, "unexpected end of formula"));
        let identity_catalogs: &craft_i18n::Embedded = &[("fr", "", "@msg\tunexpected {token}\tunexpected {token}\n")];
        let (identity, problems) = I18n::new(identity_catalogs, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = identity.from_code("fr").unwrap();
        let identity_catalogs = [fixture(identity_catalogs)];
        let chain = message_catalog_chain("fr", &identity_catalogs);
        assert!(!diagnostic_translation_exists(&chain, "unexpected {token}"));
        assert!(diagnostic_template_keys().contains("missing picture {target}"));
        assert!(!diagnostic_translation_exists(&chain, "missing picture logo.png"));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn equation_diagnostics_use_their_runtime_lookup_kind() {
        let fixed = "{subarray} can contain only one column";
        static FIXED: &craft_i18n::Embedded = &[("fr", "", "\t{subarray} can contain only one column\t{subarray} ne peut contenir qu'une colonne\n")];
        let (i18n, problems) = I18n::new(FIXED, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(FIXED)];
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), fixed));

        let template = "Invalid color: '{color}'";
        assert!(equation_template_keys().contains(template));
        static MESSAGE: &craft_i18n::Embedded = &[("fr", "", "@msg\tInvalid color: '{color}'\tCouleur invalide : '{color}'\n")];
        let (i18n, problems) = I18n::new(MESSAGE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(MESSAGE)];
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), template));

        static LITERAL: &craft_i18n::Embedded = &[("fr", "", "@msg\tUndefined control sequence: {{name}}\tSéquence inconnue : {{name}}\n")];
        let (i18n, problems) = I18n::new(LITERAL, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(LITERAL)];
        assert!(!diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), "Undefined control sequence: {name}"));

        static DYNAMIC: &craft_i18n::Embedded = &[("fr", "", "@msg\tUndefined control sequence: {name}\tSéquence inconnue : {name}\n")];
        let (i18n, problems) = I18n::new(DYNAMIC, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(DYNAMIC)];
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), "Undefined control sequence: {name}"));

        static PLAIN: &craft_i18n::Embedded = &[("fr", "", "\tInvalid color: '{color}'\tCouleur invalide : '{color}'\n")];
        let (i18n, problems) = I18n::new(PLAIN, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(PLAIN)];
        assert!(dynamic_template_translated(&message_catalog_chain("fr", &catalogs), template).is_none());
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), "Invalid color: '{color}'"));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn quoted_equation_identity_shadows_parent_translation() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tInvalid color: '{color}'\tInvalid color: '{color}'\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tInvalid color: '{color}'\tCor inválida: '{color}'\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _regional_language = regional.from_code("pt-br").unwrap();
        let _parent_language = parent.from_code("pt").unwrap();
        let catalogs = [fixture(REGIONAL), fixture(PARENT)];
        assert!(!diagnostic_translation_exists(&message_catalog_chain("pt-br", &catalogs), "Invalid color: '{color}'"));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn equation_report_probe_fills_slots_and_preserves_literal_braces() {
        assert_eq!(
            fill_template_with_sample("Invalid color: '{color}' {{literal}}", 'a', None).0,
            "Invalid color: '__gridcraft_report_probe_a_0__' {{literal}}"
        );
        assert!(diagnostic_template_keys().contains("missing `area` (rows|columns|values|filters)"));
        assert!(diagnostic_template_keys().contains("There's a problem with this formula:"));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn dynamic_template_coverage_matches_filled_messages() {
        let template = "no sheet named `{sheet}`";
        static LITERAL: &craft_i18n::Embedded = &[("fr", "", "@msg\tno sheet named `{{sheet}}`\tAucune feuille littérale {{sheet}}\n")];
        let (i18n, problems) = I18n::new(LITERAL, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(LITERAL)];
        assert!(!diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), template));

        static MESSAGE: &craft_i18n::Embedded = &[("fr", "", "@msg\tno sheet named `{name}`\tFeuille inconnue : `{name}`\n")];
        let (i18n, problems) = I18n::new(MESSAGE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(MESSAGE)];
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), template));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn invalid_code_point_probe_catches_an_identity_row_from_ratex() {
        let key = r"\@char with invalid code point {code}";
        let message = r"\@char with invalid code point 268435455";
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\t\\\\@char with invalid code point 268435455\t\\\\@char with invalid code point 268435455\n@msg\t\\\\@char with invalid code point {code}\tPoint invalide {code}\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(CATALOGS)];
        assert!(equation_template_keys().contains(key));
        assert_eq!(catalogs[0].i18n.message(catalogs[0].locale, message), message);
        assert!(!diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), key));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn formula_wrapper_prefix_requires_an_exact_row() {
        let key = "There's a problem with this formula:";
        static BROAD: &craft_i18n::Embedded = &[("fr", "", "@msg\tThere's a problem with {subject}:\tProblème avec {subject} :\n")];
        let (i18n, problems) = I18n::new(BROAD, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let broad = [fixture(BROAD)];
        assert!(!diagnostic_translation_exists(&message_catalog_chain("fr", &broad), key));

        static EXACT: &craft_i18n::Embedded = &[("fr", "", "@msg\tThere's a problem with this formula:\tProblème dans la formule :\n")];
        let (i18n, problems) = I18n::new(EXACT, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let exact = [fixture(EXACT)];
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &exact), key));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn codepoint_plural_identity_at_a_producer_boundary_blocks_template_coverage() {
        let key = r"\@char with invalid code point {code}";
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msgplural\t\\\\@char with invalid code point 1114113|\\\\@char with invalid code point 1114114\t\\\\@char with invalid code point 1114113|\\\\@char with invalid code point 1114113\n@msg\t\\\\@char with invalid code point {code}\tPoint invalide {code}\n",
        )];
        let catalog = fixture(CATALOGS);
        let message = r"\@char with invalid code point 1114113";
        assert_eq!(catalog.i18n.message(catalog.locale, message), message);
        assert!(!diagnostic_translation_exists(&[&catalog], key));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn plural_diagnostic_rows_match_numeric_capture_aliases() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msgplural\tprooftree ended with {n} proof stack item(s), expected 1|prooftree ended with {n} proof stack item(s), expected 1\tprooftree ended with {n} élément de pile, expected 1|prooftree ended with {n} éléments de pile, expected 1\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let key = "prooftree ended with {count} proof stack item(s), expected 1";
        let catalogs = [fixture(CATALOGS)];
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), key));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn numeric_template_coverage_preserves_capture_relationships() {
        let template = "Too many math in a row: expected {expected}, but got {got}";
        static REPEATED: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tToo many math in a row: expected {x}, but got {x}\tTrop de mathématiques {x}, {x} en ligne\n")];
        let (i18n, problems) = I18n::new(REPEATED, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(REPEATED)];
        assert!(!diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), template));

        static DISTINCT: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tToo many math in a row: expected {expected}, but got {got}\tTrop de mathématiques : attendu {expected}, reçu {got}\n",
        )];
        let (i18n, problems) = I18n::new(DISTINCT, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(DISTINCT)];
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), template));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn alignedat_report_probes_only_possible_expected_got_pairs() {
        let template = "Too many math in a row: expected {expected}, but got {got}";
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tToo many math in a row: expected 2, but got 2\tToo many math in a row: expected 2, but got 2\n@msg\tToo many math in a row: expected {expected}, but got {got}\tAttendu {expected}, reçu {got}\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(CATALOGS)];

        assert_eq!(
            catalogs[0].i18n.message(_language, "Too many math in a row: expected 2, but got 2"),
            "Too many math in a row: expected 2, but got 2"
        );
        assert_eq!(catalogs[0].i18n.message(_language, "Too many math in a row: expected 2, but got 3"), "Attendu 2, reçu 3");
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), template));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn identity_plural_probe_does_not_hide_template_translation() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msgplural\tExpected {n} item(s)|Expected {n} item(s)\tExpected {n} item(s)|Expected {n} item(s)\n@msg\tExpected {count} item(s)\tCompteur {count} item(s)\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        assert_eq!(i18n.message(_language, "Expected 2 item(s)"), "Expected 2 item(s)");
        assert_eq!(i18n.message(_language, "Expected __gridcraft_report_probe_a_0__ item(s)"), "Compteur __gridcraft_report_probe_a_0__ item(s)");
        assert_eq!(dynamic_template_translated(&[&fixture(CATALOGS)], "Expected {count} item(s)"), Some(false));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn plural_diagnostic_rows_match_quoted_numeric_captures() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("fr", "", "@msgplural\tInvalid size: '{n}'|Invalid size: '{n}'\tTaille invalide : '{n}'|Taille invalide : '{n}'\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let key = "Invalid size: '{size}'";
        let catalogs = [fixture(CATALOGS)];
        // Invalid size accepts arbitrary strings: numeric-only rows do not cover the family.
        assert!(!diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), key));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn regional_identity_diagnostic_stops_parent_template_fallback() {
        let key = "missing `area` (rows|columns|values|filters)";
        static REGIONAL: &craft_i18n::Embedded =
            &[("pt-br", "", "@msg\tmissing `area` (rows|columns|values|filters)\tmissing `area` (rows|columns|values|filters)\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tmissing {parameter}\tFalta {parameter}\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _regional_language = regional.from_code("pt-br").unwrap();
        let _parent_language = parent.from_code("pt").unwrap();
        let catalogs = [fixture(REGIONAL), fixture(PARENT)];
        assert!(!diagnostic_translation_exists(&message_catalog_chain("pt-br", &catalogs), key));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn captured_message_rows_are_counted_like_runtime_translations() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tunexpected {token}\tunexpected {token}\n@msg\tend of formula\tfin de la formule\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(CATALOGS)];
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), "unexpected end of formula"));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn exact_formula_and_import_diagnostics_are_reported() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tThe formula is empty.\tLa formule est vide.\n@msg\tThe workbook is protected and cannot be changed.\tLe classeur est protégé et ne peut pas être modifié.\n@msg\ta linked (not embedded) picture was skipped\tUne image liée a été ignorée.\n@msg\tXLSB module sheets were skipped.\tLes feuilles de module XLSB ont été ignorées.\n@msg\tXLSB non-worksheet sheets were skipped.\tLes feuilles XLSB non-worksheet ont été ignorées.\n@msg\tInvalid XLSB merged ranges were skipped.\tLes plages fusionnées XLSB invalides ont été ignorées.\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(CATALOGS)];
        let chain = message_catalog_chain("fr", &catalogs);
        assert!(diagnostic_template_keys().contains("The formula is empty."));
        assert!(diagnostic_template_keys().contains("The workbook is protected and cannot be changed."));
        assert!(diagnostic_translation_exists(&chain, "The workbook is protected and cannot be changed."));
        assert!(diagnostic_translation_exists(&chain, "XLSB module sheets were skipped."));
        assert!(diagnostic_translation_exists(&chain, "Invalid XLSB merged ranges were skipped."));
        assert!(diagnostic_template_keys().contains("XLSB module sheets were skipped."));
        assert!(diagnostic_template_keys().contains("XLSB non-worksheet sheets were skipped."));
        assert!(diagnostic_translation_exists(&chain, "XLSB non-worksheet sheets were skipped."));
        assert!(diagnostic_template_keys().contains("Invalid XLSB merged ranges were skipped."));
        assert!(diagnostic_translation_exists(&chain, "The formula is empty."));
        assert!(diagnostic_translation_exists(&chain, "a linked (not embedded) picture was skipped"));
        for key in ["array rows must have the same length", "formula is nested too deeply", "invalid 3-D reference", "too many arguments"] {
            assert!(diagnostic_template_keys().contains(key), "missing inventory key: {key}");
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn fixed_drawing_warning_rows_are_reported() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\ta histogram, waterfall, treemap… chart without its chart part was skipped\tGraphique ignoré\n@msg\tgrouped shapes are not supported and were skipped\tFormes groupées ignorées\n@msg\tan embedded object (diagram, OLE…) was skipped\tObjet incorporé ignoré\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(CATALOGS)];
        let chain = message_catalog_chain("fr", &catalogs);
        for key in [
            "a histogram, waterfall, treemap… chart without its chart part was skipped",
            "grouped shapes are not supported and were skipped",
            "an embedded object (diagram, OLE…) was skipped",
        ] {
            assert!(diagnostic_template_keys().contains(key), "missing inventory key: {key}");
            assert!(diagnostic_translation_exists(&chain, key), "{key}");
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn import_warning_coverage_accepts_runtime_generic_templates() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "@msg\ta linked {rest}\tImage liée {rest}\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let warning = "a linked (not embedded) picture was skipped";
        assert_eq!(i18n.message(_language, warning), "Image liée (not embedded) picture was skipped");
        let catalogs = [fixture(CATALOGS)];
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), warning));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn import_warning_exact_row_falls_back_to_parent_catalog() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "")];
        static PARENT: &craft_i18n::Embedded =
            &[("pt", "", "@msg\ta linked (not embedded) picture was skipped\tUma imagem vinculada foi ignorada\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _regional_language = regional.from_code("pt-br").unwrap();
        let _parent_language = parent.from_code("pt").unwrap();
        let catalogs = [fixture(REGIONAL), fixture(PARENT)];
        assert!(diagnostic_translation_exists(&message_catalog_chain("pt-br", &catalogs), "a linked (not embedded) picture was skipped"));
    }

    #[cfg(feature = "engine")]
    #[test]
    fn xlsb_future_record_warning_is_reported() {
        let key = "unsupported XLSB future-record and alternate-content blocks were skipped";
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tunsupported XLSB future-record and alternate-content blocks were skipped\tLes blocs XLSB non pris en charge ont été ignorés\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let _language = i18n.from_code("fr").unwrap();
        let catalogs = [fixture(CATALOGS)];
        assert!(diagnostic_template_keys().contains(key));
        assert!(diagnostic_translation_exists(&message_catalog_chain("fr", &catalogs), key));
    }

    #[test]
    fn a_checkout_is_counted_or_reported_as_not_counted() {
        let checkout = TestRoot::new("checkout");
        for (file, text) in [
            ("hi/gridcraft.tsv", "\tPaste\tx\n"),
            ("pt-BR/gridcraft.tsv", "\tPaste\tx\n"),
            ("pt/common.tsv", "\tUndo\tx\n"),
            ("fr/common.tsv", "\tPaste\tColler\n"),
        ] {
            let path = checkout.join("locales").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let own = BTreeMap::from([("de".to_owned(), BTreeSet::from(["Paste".to_owned(), "Undo".to_owned()]))]);
        let languages = "Self::Hi => \"hi\", Self::PtBr => \"pt\",";
        let mut catalogs = own.clone();
        let note = count_shared(&mut catalogs, &checkout, languages);
        // Not UTF-8, so it can't be read; and a _language GridCraft doesn't have.
        let invalid = checkout.join("locales/xx/common.tsv");
        std::fs::create_dir_all(invalid.parent().unwrap()).unwrap();
        std::fs::write(invalid, [0xff]).unwrap();
        let mut rejected = own.clone();
        let rejected_note = count_shared(&mut rejected, &checkout, languages);
        assert_eq!(rejected, own, "a checkout the build drops counts for nothing");
        assert!(rejected_note.contains("not counted"), "{rejected_note}");
        if cfg!(feature = "engine") {
            assert_eq!(note, "");
            assert_eq!(catalogs.keys().collect::<Vec<_>>(), ["de", "hi", "pt"]);
            assert_eq!(catalogs["hi"], BTreeSet::from(["Paste".to_owned()]));
            assert_eq!(catalogs["pt"], own["de"], "pt-br falls back to pt");
            assert!(rejected_note.contains("common.tsv"), "{rejected_note}");
            let missing = count_shared(&mut rejected, &checkout, languages);
            assert!(missing.contains("not counted"), "a missing checkout is reported: {missing}");
        } else {
            assert!(note.contains("not counted"), "{note}");
            assert_eq!(catalogs, own, "no _language is listed with an empty catalog");
        }
    }

    /// A checkout with one Hindi row, under `target/` so that it has a relative path on any drive.
    #[cfg(feature = "engine")]
    fn hindi_checkout(name: &str) -> (TestRoot, std::path::PathBuf) {
        let checkout = TestRoot::relative(name);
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
        assert_eq!(from_absolute, (true, String::new()));
        assert!(!from_relative.0, "the build drops a relative CRAFT_I18N_DIR");
        assert!(from_relative.1.contains("not counted") && from_relative.1.contains("absolute"), "{}", from_relative.1);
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
        assert_eq!(largest, (true, String::new()));
        assert!(!oversize.0, "the build drops a checkout with an oversize catalog");
        assert!(oversize.1.contains("not counted") && oversize.1.contains("larger than"), "{}", oversize.1);
    }

    #[test]
    fn inventory_keys_rejects_bad_shapes_and_stops_at_its_initializer() {
        let source = "pub(super) const INTERFACE: &[&str] = &[\"Paste\", \"Long \\u{2026}\"];";
        assert_eq!(inventory_keys(source).unwrap().iter().map(String::as_str).collect::<Vec<_>>(), ["Long …", "Paste"]);
        assert_eq!(inventory_keys(&format!("{source} const OTHER: &[&str] = &[\"Not a key\"];")).unwrap().len(), 2);
        assert!(inventory_keys("pub(super) const INTERFACE: &[&str] = something_else;").is_err());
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
}
