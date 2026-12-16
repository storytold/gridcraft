//! Headless GridCraft.
//!
//! ```text
//! gridcraft-cli info <file> [--json]
//! gridcraft-cli convert <in> <out> [--sheet NAME]
//! gridcraft-cli eval <formula> [--in FILE] [--sheet S] [--cell A1] [--json]
//! gridcraft-cli cat <file> [--range A1:D20] [--sheet S] [--formulas] [--csv]
//! gridcraft-cli check <file-or-dir>... [--json] [--tolerance 1e-9] [--max-report N]
//! gridcraft-cli run [--in FILE | --sample NAME] [--cmd 'id={json}']... [--script FILE.jsonl] [--out FILE] [--print RANGE] [--quiet]
//! gridcraft-cli commands [--json] [--search X]
//! gridcraft-cli functions [--json] [--search X] [--category C]
//! gridcraft-cli mcp [--headless] [--when-closed launch|headless|error] [--in FILE | --sample NAME]
//!                   [--automation-read-root DIR] [--automation-write-root DIR]
//! gridcraft-cli send <port> <method> [json]
//! gridcraft-cli sandbox-check [--read PATH]... [--exec PATH]... [-- PROGRAM ARGS...]
//! gridcraft-cli version | --version
//! ```
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

use std::process::ExitCode;

/// `println!` that ends the program quietly when stdout is closed (`gridcraft-cli commands |
/// head`) instead of panicking on a broken pipe.
macro_rules! outln {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        if let Err(e) = writeln!(std::io::stdout(), $($arg)*) {
            $crate::stdout_failed(e);
        }
    }};
}

mod check;
mod sandbox_check;

use gridcraft_engine::Session;
use gridcraft_vector::{FaceId, FontRequest, FontResolver, ResolvedFace};
use serde_json::{Value, json};
use std::sync::Arc;

/// Bundled-only metafile font resolver for headless runs (GC-EMF-006 §6): the two
/// epaint faces, no system font discovery, deterministic on every host. Fallback
/// candidates are not glyph-checked here; layout's whole-grapheme coverage check
/// accepts or rejects them within the shared budgets.
struct BundledHeadless {
    faces: Vec<(&'static str, ResolvedFace)>,
}

impl BundledHeadless {
    fn new() -> Self {
        let mut faces = Vec::new();
        for (family, bytes, weight) in [("Ubuntu", epaint_default_fonts::UBUNTU_LIGHT, 300.0), ("Hack", epaint_default_fonts::HACK_REGULAR, 400.0)] {
            let id = FaceId(faces.len() as u64 + 1);
            if let Ok(face) = ResolvedFace::from_bytes(id, Arc::from(bytes), 0, Arc::default(), weight, false) {
                faces.push((family, face));
            }
        }
        Self { faces }
    }
}

impl FontResolver for BundledHeadless {
    fn resolve(&self, request: &FontRequest) -> Option<ResolvedFace> {
        let family = request.family.trim();
        let hit = self.faces.iter().find(|(name, _)| name.eq_ignore_ascii_case(family));
        let (_, face) = hit.or_else(|| self.faces.first())?;
        let mut face = face.clone();
        face.substituted = hit.is_none() || face.weight != f32::from(request.weight) || face.italic != request.italic;
        Some(face)
    }
    fn fallback_for(&self, _ch: char, exclude: &[FaceId]) -> Option<ResolvedFace> {
        self.faces.iter().map(|(_, f)| f).find(|f| !exclude.contains(&f.id)).cloned().map(|mut f| {
            f.substituted = true;
            f
        })
    }
}

/// A session with the headless bundled metafile resolver installed, so PDF
/// export (convert/run --print) resolves text metafiles without a window.
fn headless_session() -> Session {
    let mut s = Session::new();
    s.font_resolver = Some(Arc::new(BundledHeadless::new()));
    s
}

/// Installs the bundled resolver on an automatic-MCP fallback headless
/// session (CR-007): `LiveBackend` creates those via `Headless::new()`
/// (no resolver) unless `cfg.prepare` says otherwise.
fn prepare_bundled(headless: &mut gridcraft_mcp::Headless) -> Result<(), String> {
    headless.session.font_resolver = Some(Arc::new(BundledHeadless::new()));
    Ok(())
}

const USAGE: &str = "usage:
  gridcraft-cli info <file> [--json]                      sheets, used ranges, tables, charts, names
  gridcraft-cli convert <in> <out> [--sheet NAME]         xlsx/csv/tsv/json/html/pdf by extension
  gridcraft-cli eval <formula> [--in FILE] [--sheet S] [--cell A1] [--json]
  gridcraft-cli cat <file> [--range A1:D20] [--sheet S] [--formulas] [--csv]
  gridcraft-cli check <file-or-dir>... [--json] [--tolerance 1e-9] [--max-report N]
                     cached-value calc oracle + XLSX round-trip fidelity (exit 1 on any difference)
  gridcraft-cli run [--in FILE | --sample NAME] [--cmd 'id={json}']... [--script FILE.jsonl]
                     [--out FILE] [--print RANGE] [--quiet]
                     a script line is id={json} or {\"command\": \"id\", \"params\": {…}};
                     blank lines and lines starting with # or // are skipped
  gridcraft-cli commands [--json] [--search X]
  gridcraft-cli functions [--json] [--search X] [--category C]
  gridcraft-cli mcp [--headless] [--when-closed launch|headless|error] [--in FILE | --sample NAME]
                    [--automation-read-root DIR] [--automation-write-root DIR]
                     the open GridCraft window while AI agents may use it (ArtCraft Launcher ›
                     Settings › AI agents), otherwise a session without a window; --headless,
                     --in and --sample always use one
  gridcraft-cli send <port> <method> [json]
  gridcraft-cli sandbox-check [--read PATH]... [--exec PATH]... [-- PROGRAM ARGS...]
                     whether this system confines programs (no program: a confined self-test)
  gridcraft-cli version";

/// stdout went away. A reader that stopped early (a closed pipe) ends the program quietly; any
/// other write error is reported.
fn stdout_failed(e: std::io::Error) -> ! {
    if e.kind() == std::io::ErrorKind::BrokenPipe {
        std::process::exit(0);
    }
    eprintln!("gridcraft-cli: can't write to stdout: {e}");
    std::process::exit(1);
}

/// The first Launcher-profile argument in `args`, in either its separate or `=` form. Only the
/// tokens a shell would see before `--` count: after it they are file names.
fn launch_profile_argument(args: &[std::ffi::OsString]) -> Option<String> {
    for arg in args {
        if arg == "--" {
            return None;
        }
        let text = arg.to_string_lossy();
        for flag in ["--launch-profile", "--profile-root"] {
            if text == flag || text.starts_with(&format!("{flag}=")) {
                return Some(flag.to_string());
            }
        }
    }
    None
}

fn main() -> ExitCode {
    // A confined launcher run (and its probes) comes first, before anything else starts.
    let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if let Some(code) = gridcraft_sandbox::handle_args(&raw) {
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    // The nightly profile protocol belongs to the desktop app: the Launcher's selector is not a
    // CLI option, and a CLI that silently ignored it would act on the wrong files.
    if let Some(flag) = launch_profile_argument(&raw) {
        eprintln!("gridcraft-cli: {flag} belongs to the GridCraft desktop app, not this CLI");
        return ExitCode::from(2);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or_default();
    let r = match args.first().map(String::as_str) {
        Some("--version" | "-V" | "version") => {
            outln!("gridcraft-cli {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("--help" | "-h" | "help") => {
            outln!("{USAGE}");
            Ok(())
        }
        Some("info") => info(rest),
        Some("convert") => convert(rest),
        Some("eval") => eval(rest),
        Some("cat") => cat(rest),
        Some("run") => run(rest),
        Some("check") => return check::main(rest),
        Some("sandbox-check") => return sandbox_check::main(rest),
        Some("commands") => commands(rest),
        Some("functions") => functions(rest),
        Some("mcp") => mcp(rest),
        Some("send") => send(rest),
        Some(other) => Err(format!("unknown subcommand `{other}`\n{USAGE}")),
        None => Err(USAGE.to_string()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("gridcraft-cli: {e}");
            ExitCode::FAILURE
        }
    }
}

// ---------------------------------------------------------------- argument parsing

/// Parsed arguments: positionals, `--flag value` options and boolean `--switch`es.
struct Args {
    positional: Vec<String>,
    opts: Vec<(String, String)>,
    switches: Vec<String>,
}

impl Args {
    /// `with_value` lists the options that take a value; `switches` the boolean ones. Anything
    /// else starting with `--` is an error.
    fn parse(args: &[String], with_value: &[&str], switches: &[&str]) -> Result<Args, String> {
        let mut out = Args { positional: vec![], opts: vec![], switches: vec![] };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if let Some(name) = a.strip_prefix("--").filter(|n| !n.is_empty()) {
                let (name, inline) = match name.split_once('=') {
                    Some((n, v)) => (n, Some(v.to_string())),
                    None => (name, None),
                };
                if with_value.contains(&name) {
                    let v = match inline {
                        Some(v) => v,
                        None => it.next().cloned().ok_or_else(|| format!("--{name} needs a value"))?,
                    };
                    out.opts.push((name.to_string(), v));
                } else if switches.contains(&name) && inline.is_none() {
                    out.switches.push(name.to_string());
                } else {
                    return Err(format!("unknown option --{name}"));
                }
            } else {
                out.positional.push(a.clone());
            }
        }
        Ok(out)
    }
    fn opt(&self, name: &str) -> Option<&str> {
        self.opts.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
    fn has(&self, name: &str) -> bool {
        self.switches.iter().any(|s| s == name)
    }
    fn pos(&self, i: usize, what: &str) -> Result<&str, String> {
        self.positional.get(i).map(String::as_str).ok_or_else(|| format!("missing {what}\n{USAGE}"))
    }
    fn no_extra(&self, n: usize) -> Result<(), String> {
        match self.positional.get(n) {
            Some(x) => Err(format!("unexpected argument `{x}`")),
            None => Ok(()),
        }
    }
}

// ---------------------------------------------------------------- helpers

/// Warnings a successful command result should surface on stderr (CR-008):
/// save losses plus PDF render warnings for export/print, whose picture
/// placeholders would otherwise be silent in the CLI.
fn warning_lines(id: &str, value: &Value) -> Vec<String> {
    if !matches!(id, "file.open" | "file.save" | "file.saveAs" | "file.saveBytes" | "file.exportPdf" | "file.print" | "insert.picture") {
        return Vec::new();
    }
    value
        .get("warnings")
        .and_then(Value::as_array)
        .map(|warnings| warnings.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

fn exec(s: &mut Session, id: &str, params: Value) -> Result<Value, String> {
    let r = s.execute_headless(id, params).map_err(|e| e.to_string());
    if let Ok(value) = &r {
        for warning in warning_lines(id, value) {
            eprintln!("Warning: {warning}");
        }
    }
    r
}

fn open(path: &str) -> Result<Session, String> {
    let mut s = headless_session();
    exec(&mut s, "file.open", json!({"path": path}))?;
    Ok(s)
}

fn blank() -> Session {
    let mut s = headless_session();
    s.new_workbook();
    s
}

fn activate_sheet(s: &mut Session, sheet: Option<&str>) -> Result<(), String> {
    if let Some(name) = sheet {
        let p = match name.parse::<u64>() {
            // A number that isn't also a sheet name is an index.
            Ok(i) if s.doc().is_ok_and(|d| d.wb.sheet_index(name).is_none()) => json!({"sheet": i}),
            _ => json!({"sheet": name}),
        };
        exec(s, "sheet.activate", p)?;
    }
    Ok(())
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// A number as a person would type it: `6`, `0.5`, `1e+300`.
fn number_text(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else if n.is_finite() && (n.abs() >= 1e15 || n.abs() < 1e-5) {
        // Rust's `Display` never uses exponent form; `{:e}` omits the `+` on positive exponents.
        let s = format!("{n:e}");
        match s.split_once('e') {
            Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
            _ => s,
        }
    } else {
        format!("{n}")
    }
}

/// A computed value (as returned by `formulas.evaluate` / `sheet.read`) as plain text.
fn value_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        Value::Number(n) => n.as_f64().map(number_text).unwrap_or_else(|| n.to_string()),
        Value::String(s) => s.clone(),
        Value::Object(o) => o.get("error").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| v.to_string()),
        Value::Array(rows) => rows
            .iter()
            .map(|r| match r {
                Value::Array(cells) => cells.iter().map(value_text).collect::<Vec<_>>().join("\t"),
                other => value_text(other),
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn csv_field(s: &str, delim: char) -> String {
    if s.contains(delim) || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

// ---------------------------------------------------------------- subcommands

fn info(args: &[String]) -> Result<(), String> {
    let a = Args::parse(args, &[], &["json"])?;
    let path = a.pos(0, "<file>")?;
    a.no_extra(1)?;
    let mut s = open(path)?;
    let v = exec(&mut s, "document.inspect", json!({}))?;
    if a.has("json") {
        outln!("{}", pretty(&v));
        return Ok(());
    }
    outln!("{}", v["title"].as_str().unwrap_or(path));
    for (i, sh) in v["sheets"].as_array().into_iter().flatten().enumerate() {
        let active = if v["activeSheet"].as_u64() == Some(i as u64) { "*" } else { " " };
        let vis = sh["visibility"].as_str().filter(|x| *x != "Visible").map(|x| format!(" ({x})")).unwrap_or_default();
        outln!(
            "{active} {}{vis}: used {}, {} cells",
            sh["name"].as_str().unwrap_or("?"),
            sh["usedRange"].as_str().unwrap_or("(empty)"),
            sh["cells"].as_u64().unwrap_or(0)
        );
        for t in sh["tables"].as_array().into_iter().flatten() {
            outln!("    table {} {} ({})", t["name"].as_str().unwrap_or("?"), t["range"].as_str().unwrap_or("?"), t["style"].as_str().unwrap_or(""));
        }
        for c in sh["charts"].as_array().into_iter().flatten() {
            let title = c["title"].as_str().map(|t| format!(" \"{t}\"")).unwrap_or_default();
            outln!("    chart {}{title} at {}, {} series", c["kind"].as_str().unwrap_or("?"), c["at"].as_str().unwrap_or("?"), c["series"]);
        }
        if let Some(f) = sh["autofilter"].as_str() {
            outln!("    filter {f}");
        }
    }
    let names = v["names"].as_array().cloned().unwrap_or_default();
    if !names.is_empty() {
        outln!("names:");
        for n in names {
            outln!("  {} {}", n["name"].as_str().unwrap_or("?"), n["refersTo"].as_str().unwrap_or(""));
        }
    }
    Ok(())
}

fn convert(args: &[String]) -> Result<(), String> {
    let a = Args::parse(args, &["sheet"], &[])?;
    let input = a.pos(0, "<in>")?;
    let out = a.pos(1, "<out>")?;
    a.no_extra(2)?;
    let pdf = out.to_ascii_lowercase().ends_with(".pdf");
    if !pdf && gridcraft_engine::io::FileKind::from_path(out).is_none() {
        return Err(format!("{out}: unknown output format (use .xlsx, .csv, .tsv, .json, .html or .pdf)"));
    }
    let mut s = open(input)?;
    activate_sheet(&mut s, a.opt("sheet"))?;
    if pdf {
        let result = exec(&mut s, "file.exportPdf", json!({"path": out}))?;
        eprintln!("wrote {out} ({} bytes, {} pages)", result["bytes"], result["pages"]);
        return Ok(());
    }
    for warning in gridcraft_engine::cmd::file::save_losses(&s, "file.save", &json!({"path": out})).messages() {
        eprintln!("Warning: {warning}");
    }
    let d = s.doc().map_err(|e| e.to_string())?;
    let bytes = gridcraft_engine::io::save_file_bytes(&d.wb, out).map_err(|e| e.to_string())?;
    gridcraft_engine::io::write_file(out, &bytes).map_err(|e| e.to_string())?;
    eprintln!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}

fn eval(args: &[String]) -> Result<(), String> {
    let a = Args::parse(args, &["in", "sheet", "cell"], &["json"])?;
    let formula = a.pos(0, "<formula>")?;
    a.no_extra(1)?;
    let mut s = match a.opt("in") {
        Some(p) => open(p)?,
        None => blank(),
    };
    activate_sheet(&mut s, a.opt("sheet"))?;
    let formula = if formula.starts_with('=') { formula.to_string() } else { format!("={formula}") };
    let mut p = json!({"formula": formula});
    if let Some(c) = a.opt("cell") {
        p["cell"] = json!(c);
    }
    let v = exec(&mut s, "formulas.evaluate", p)?;
    if a.has("json") {
        outln!("{}", serde_json::to_string(&v).unwrap_or_default());
    } else {
        outln!("{}", value_text(&v));
    }
    Ok(())
}

/// Prints `range` of the active (or `sheet`) sheet as an aligned table or CSV.
fn print_range(s: &mut Session, range: Option<&str>, sheet: Option<&str>, formulas: bool, csv: bool) -> Result<(), String> {
    let mut p = json!({});
    if let Some(r) = range {
        p["range"] = json!(r);
    }
    if let Some(sh) = sheet {
        p["sheet"] = json!(sh);
    }
    let raw = exec(s, "sheet.read", p.clone())?;
    p["formatted"] = json!(true);
    p["formulas"] = json!(formulas);
    let shown = exec(s, "sheet.read", p)?;
    let rows: Vec<Vec<String>> = shown["values"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| r.as_array().into_iter().flatten().map(|c| c.as_str().map(str::to_string).unwrap_or_else(|| value_text(c))).collect())
        .collect();
    if csv {
        for r in &rows {
            outln!("{}", r.iter().map(|c| csv_field(c, ',')).collect::<Vec<_>>().join(","));
        }
        return Ok(());
    }
    let numeric = |ri: usize, ci: usize| raw["values"][ri][ci].is_number() && !formulas;
    let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..ncols).map(|c| rows.iter().filter_map(|r| r.get(c)).map(|t| t.chars().count()).max().unwrap_or(0).min(60)).collect();
    for (ri, r) in rows.iter().enumerate() {
        let mut line = String::new();
        for (ci, cell) in r.iter().enumerate() {
            let w = widths.get(ci).copied().unwrap_or(0);
            let cell: String = cell.chars().map(|c| if c == '\n' || c == '\t' { ' ' } else { c }).collect();
            if ci > 0 {
                line.push_str("  ");
            }
            if numeric(ri, ci) {
                line.push_str(&format!("{cell:>w$}"));
            } else {
                line.push_str(&format!("{cell:<w$}"));
            }
        }
        outln!("{}", line.trim_end());
    }
    Ok(())
}

fn cat(args: &[String]) -> Result<(), String> {
    let a = Args::parse(args, &["range", "sheet"], &["formulas", "csv"])?;
    let path = a.pos(0, "<file>")?;
    a.no_extra(1)?;
    let mut s = open(path)?;
    print_range(&mut s, a.opt("range"), a.opt("sheet"), a.has("formulas"), a.has("csv"))
}

/// One command from `id={json}`, `id {json}`, `id` or `{"command": id, "params": {..}}`.
fn parse_command(text: &str) -> Result<Option<(String, Value)>, String> {
    let t = text.trim();
    if t.is_empty() || t.starts_with('#') || t.starts_with("//") {
        return Ok(None);
    }
    if t.starts_with('{') {
        let v: Value = serde_json::from_str(t).map_err(|e| format!("bad JSON: {e}"))?;
        // A key this does not read is a mistake, not a comment: `{"command": …, "args": {…}}` and
        // `{"command": …, "name": "Report"}` ran the command with no parameters at all and the
        // script still exited 0, so a typo made a valid, wrong workbook (#2256).
        if let Some(o) = v.as_object() {
            let mut unknown: Vec<&str> = o.keys().map(String::as_str).filter(|k| !matches!(*k, "command" | "id" | "params")).collect();
            if !unknown.is_empty() {
                unknown.sort_unstable();
                let (plural, list) = (if unknown.len() == 1 { "key" } else { "keys" }, unknown.join("`, `"));
                return Err(format!("unknown {plural} `{list}`: a line is {{\"command\": \"id\", \"params\": {{…}}}}"));
            }
        }
        let id = v.get("command").or_else(|| v.get("id")).and_then(Value::as_str).ok_or("JSON command needs a `command` field")?;
        return Ok(Some((id.to_string(), v.get("params").cloned().unwrap_or_else(|| json!({})))));
    }
    let split = t.find(['=', ' ', '\t']);
    let (id, rest) = match split {
        Some(i) => (t.get(..i).unwrap_or(t), t.get(i + 1..).unwrap_or("").trim()),
        None => (t, ""),
    };
    let params = if rest.is_empty() { json!({}) } else { serde_json::from_str(rest).map_err(|e| format!("{id}: bad JSON params: {e}"))? };
    Ok(Some((id.to_string(), params)))
}

fn run(args: &[String]) -> Result<(), String> {
    let a = Args::parse(args, &["in", "sample", "cmd", "script", "out", "print", "sheet"], &["quiet", "csv", "formulas"])?;
    a.no_extra(0)?;
    let mut s = match (a.opt("in"), a.opt("sample")) {
        (Some(_), Some(_)) => return Err("give --in or --sample, not both".into()),
        (Some(p), None) => open(p)?,
        (None, Some(name)) => {
            let mut s = headless_session();
            exec(&mut s, "file.new", json!({"sample": name}))?;
            s
        }
        (None, None) => blank(),
    };
    let quiet = a.has("quiet");
    let mut step = 0usize;
    for (name, value) in &a.opts {
        let cmds: Vec<(String, Value, String)> = match name.as_str() {
            "cmd" => parse_command(value)?.map(|(id, p)| vec![(id, p, "--cmd".to_string())]).unwrap_or_default(),
            "script" => {
                let text = std::fs::read_to_string(value).map_err(|e| format!("{value}: {e}"))?;
                let mut v = Vec::new();
                for (i, line) in text.lines().enumerate() {
                    if let Some((id, p)) = parse_command(line).map_err(|e| format!("{value}:{}: {e}", i + 1))? {
                        v.push((id, p, format!("{value}:{}", i + 1)));
                    }
                }
                v
            }
            _ => continue,
        };
        for (id, p, origin) in cmds {
            step += 1;
            let r = exec(&mut s, &id, p).map_err(|e| format!("step {step} ({origin}, {id}): {e}"))?;
            if !quiet && !r.is_null() {
                outln!("{}", serde_json::to_string(&json!({"command": id, "result": r})).unwrap_or_default());
            }
        }
    }
    if let Some(out) = a.opt("out") {
        let r = exec(&mut s, "file.save", json!({"path": out}))?;
        eprintln!("wrote {out} ({} bytes)", r["bytes"]);
    }
    for (name, range) in &a.opts {
        if name == "print" {
            let range = if range.is_empty() || range == "used" { None } else { Some(range.as_str()) };
            print_range(&mut s, range, a.opt("sheet"), a.has("formulas"), a.has("csv"))?;
        }
    }
    Ok(())
}

fn commands(args: &[String]) -> Result<(), String> {
    let a = Args::parse(args, &["search"], &["json"])?;
    let q = a.opt("search").or(a.positional.first().map(String::as_str)).map(str::to_ascii_lowercase);
    let s = headless_session();
    let list: Vec<_> = s
        .commands()
        .into_iter()
        .filter(|c| {
            q.as_ref().is_none_or(|q| {
                c.id.to_ascii_lowercase().contains(q.as_str())
                    || c.label.to_ascii_lowercase().contains(q.as_str())
                    || c.menu.iter().any(|m| m.to_ascii_lowercase().contains(q.as_str()))
            })
        })
        .collect();
    if a.has("json") {
        // Enablement depends on a live workbook; not meaningful here.
        let v: Vec<Value> =
            list.iter().map(|c| json!({"id": c.id, "label": c.label, "menu": c.menu, "shortcut": c.shortcut, "params": c.params})).collect();
        outln!("{}", pretty(&Value::Array(v)));
        return Ok(());
    }
    let w = list.iter().map(|c| c.id.len()).max().unwrap_or(0);
    for c in &list {
        let sc = c.shortcut.map(|s| format!(" [{s}]")).unwrap_or_default();
        let menu = if c.menu.is_empty() { String::new() } else { format!(" ({})", c.menu.join(" > ")) };
        outln!("{:<w$}  {}{menu}{sc}", c.id, c.label.trim_end_matches('…'));
        outln!("{:<w$}    {}", "", c.params);
    }
    eprintln!("{} commands", list.len());
    Ok(())
}

fn functions(args: &[String]) -> Result<(), String> {
    let a = Args::parse(args, &["search", "category"], &["json"])?;
    let mut p = json!({});
    if let Some(q) = a.opt("search").or(a.positional.first().map(String::as_str)) {
        p["search"] = json!(q);
    }
    if let Some(c) = a.opt("category") {
        p["category"] = json!(c);
    }
    let mut s = headless_session();
    let v = exec(&mut s, "formulas.functions", p)?;
    if a.has("json") {
        outln!("{}", pretty(&v));
        return Ok(());
    }
    let list = v.as_array().cloned().unwrap_or_default();
    for f in &list {
        let sig = f["signature"].as_str().or(f["name"].as_str()).unwrap_or("?");
        outln!("{sig}");
        let cat = f["category"].as_str().unwrap_or("");
        let desc = f["description"].as_str().unwrap_or("");
        outln!("    {cat}: {desc}");
    }
    eprintln!("{} functions", list.len());
    Ok(())
}

/// The stderr line `mcp --connect` prints: the flag works for one more release.
const CONNECT_DEPRECATED: &str = "gridcraft-cli: --connect is deprecated and will be removed in a later release; plain `gridcraft-cli mcp` finds the open GridCraft window while AI agents are on in ArtCraft Launcher › Settings › AI agents";

/// Validate MCP arguments without opening files, connecting or starting a server.
fn mcp_args(args: &[String]) -> Result<Args, String> {
    let a = Args::parse(args, &["connect", "in", "sample", "automation-read-root", "automation-write-root", "when-closed"], &["headless"])?;
    a.no_extra(0)?;
    for option in ["automation-read-root", "automation-write-root"] {
        if a.opts.iter().filter(|(name, _)| name == option).count() > 1 {
            return Err(format!("--{option} may be given only once"));
        }
        if a.opt(option) == Some("") {
            return Err(format!("--{option} must name an existing directory"));
        }
    }
    if a.opt("connect").is_some() && (a.opt("automation-read-root").is_some() || a.opt("automation-write-root").is_some()) {
        return Err("automation roots require headless MCP; --connect cannot enforce them in the desktop app".into());
    }
    if a.opt("connect").is_some() && (a.has("headless") || a.opt("when-closed").is_some()) {
        return Err("--connect names a `gridcraft --control` app itself; --headless and --when-closed are for plain `mcp`".into());
    }
    if let Some(choice) = a.opt("when-closed") {
        if craft_control::agents::WhenAppClosed::parse(choice).is_none() {
            return Err(format!("--when-closed must be launch, headless or error, not `{choice}`"));
        }
        if a.has("headless") || a.opt("in").is_some() || a.opt("sample").is_some() {
            return Err("--when-closed is for the open window; --headless, --in and --sample never reach it".into());
        }
    }
    Ok(a)
}

/// `mcp`: the open GridCraft window while the person lets agents use it, found through its
/// connection file on every tool call, otherwise a headless session (`gridcraft_mcp::agents`).
/// `--headless` (or `--in`/`--sample`, which name a headless workbook) always runs headless.
/// `--connect PORT|HOST:PORT` drives an app started with `gridcraft --control PORT` (deprecated).
/// JSON-RPC on stdin/stdout; logs on stderr.
fn mcp(args: &[String]) -> Result<(), String> {
    use gridcraft_mcp::agents::{LiveBackend, LiveConfig};
    use gridcraft_mcp::{Backend, Headless, Server};
    let a = mcp_args(args)?;
    let read_root = a.opt("automation-read-root");
    let write_root = a.opt("automation-write-root");
    let roots = gridcraft_engine::file_access::AutomationRoots::new(read_root.map(std::path::Path::new), write_root.map(std::path::Path::new))?;
    let headless_only = a.has("headless") || a.opt("in").is_some() || a.opt("sample").is_some();
    let settings_dir = gridcraft_mcp::agents::settings_dir();
    let backend: Box<dyn Backend> = match (a.opt("connect"), settings_dir) {
        (Some(c), _) => {
            eprintln!("{CONNECT_DEPRECATED}");
            Box::new(gridcraft_mcp::agents::control_window(c)?)
        }
        (None, Some(dir)) if !headless_only => {
            let mut cfg = LiveConfig::new(dir);
            cfg.when_closed = a.opt("when-closed").and_then(craft_control::agents::WhenAppClosed::parse);
            cfg.read_root = read_root.map(std::path::PathBuf::from);
            cfg.write_root = write_root.map(std::path::PathBuf::from);
            cfg.launch = std::env::current_exe().ok().and_then(|cli| craft_control::agents::launcher(&cli, gridcraft_mcp::agents::APP_EXE));
            cfg.prepare = Some(Box::new(prepare_bundled));
            Box::new(LiveBackend::new(cfg))
        }
        (None, None) if !headless_only && a.opt("when-closed").is_some() => {
            return Err("no settings folder (APPDATA or HOME is not set), so the open GridCraft window can't be found;                         use --headless for a session without a window"
                .into());
        }
        (None, _) => {
            // As in every Craft app: each automation root grants that direction of file access and
            // an omitted one denies it, so with neither the session opens and saves nothing. With
            // roots, they apply before --in, and to worker threads as well as calls arriving over
            // MCP; without them, the --in file the command names is opened before that.
            let open_session = || -> Result<Session, String> {
                Ok(match (a.opt("in"), a.opt("sample")) {
                    (Some(p), _) => open(p)?,
                    (None, Some(name)) => {
                        let mut s = headless_session();
                        exec(&mut s, "file.new", json!({"sample": name}))?;
                        s
                    }
                    (None, None) => blank(),
                })
            };
            let (session, roots) = match roots {
                Some(roots) => {
                    if !gridcraft_engine::file_access::confine_process(roots.clone()) {
                        return Err("automation roots were already configured for this process".into());
                    }
                    (open_session()?, roots)
                }
                None => {
                    let session = open_session()?;
                    let none = gridcraft_engine::file_access::AutomationRoots::none();
                    gridcraft_engine::file_access::confine_process(none.clone());
                    (session, none)
                }
            };
            Box::new(Headless::with_session(session).with_automation_roots(Some(roots)))
        }
    };
    eprintln!("gridcraft-cli: MCP server on stdio ({})", backend.describe());
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    Server::new(backend).serve(stdin.lock(), stdout.lock()).map_err(|e| e.to_string())
}

/// `send PORT METHOD [JSON]`: one control-channel request to a running `gridcraft --control` app.
fn send(args: &[String]) -> Result<(), String> {
    use gridcraft_mcp::Backend;
    let port = args.first().ok_or_else(|| format!("missing <port>\n{USAGE}"))?;
    let method = args.get(1).ok_or_else(|| format!("missing <method>\n{USAGE}"))?;
    let params: Value = match args.get(2) {
        Some(t) => serde_json::from_str(t).map_err(|e| format!("bad JSON params: {e}"))?,
        None => json!({}),
    };
    if let Some(x) = args.get(3) {
        return Err(format!("unexpected argument `{x}`"));
    }
    let v = gridcraft_mcp::agents::control_window(port)?.call(method, params)?;
    outln!("{}", pretty(&v));
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// The Launcher's nightly selector belongs to the desktop app; the CLI says so and exits 2
    /// rather than acting on whatever it thinks the file list is.
    #[test]
    fn launcher_profile_arguments_are_refused_in_both_forms_and_only_before_the_delimiter() {
        let args = |values: &[&str]| values.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert_eq!(launch_profile_argument(&args(&["--launch-profile", "nightly-v1"])).as_deref(), Some("--launch-profile"));
        assert_eq!(launch_profile_argument(&args(&["--profile-root", "/tmp/p", "info", "a.xlsx"])).as_deref(), Some("--profile-root"));
        assert_eq!(launch_profile_argument(&args(&["--profile-root=/tmp/p"])).as_deref(), Some("--profile-root"));
        assert_eq!(launch_profile_argument(&args(&["info", "--launch-profile=nightly-v1"])).as_deref(), Some("--launch-profile"));
        // After `--` they are file names, exactly as the desktop app parses them.
        assert_eq!(launch_profile_argument(&args(&["--", "--launch-profile", "nightly-v1"])), None);
        assert_eq!(launch_profile_argument(&args(&["--", "--profile-root=/tmp/p"])), None);
        assert_eq!(launch_profile_argument(&args(&["info", "a.xlsx", "--json"])), None);
        assert_eq!(launch_profile_argument(&[]), None);
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse_command("home.bold={\"range\":\"A1\"}").unwrap(), Some(("home.bold".into(), json!({"range": "A1"}))));
        assert_eq!(parse_command("edit.undo").unwrap(), Some(("edit.undo".into(), json!({}))));
        assert_eq!(
            parse_command("cell.set {\"cell\":\"A1\",\"input\":\"=1\"}").unwrap(),
            Some(("cell.set".into(), json!({"cell": "A1", "input": "=1"})))
        );
        assert_eq!(parse_command("{\"command\":\"edit.redo\"}").unwrap(), Some(("edit.redo".into(), json!({}))));
        assert_eq!(parse_command("  # comment").unwrap(), None);
        assert!(parse_command("x={bad").is_err());
        // A key this does not read is a mistake: the command used to run with no parameters and
        // the script still exited 0, so a typo made a valid, wrong workbook (#2256).
        for (line, named) in [
            (r#"{"command":"home.insertSheet","args":{"name":"R"}}"#, "`args`"),
            (r#"{"command":"home.insertSheet","name":"R"}"#, "`name`"),
            (r#"{"command":"home.insertSheet","params":{},"note":"why"}"#, "`note`"),
        ] {
            let e = parse_command(line).expect_err("refused");
            assert!(e.contains("unknown key") && e.contains(named), "{line}: {e}");
            assert!(e.contains(r#"{"command": "id", "params": {…}}"#), "{line}: {e}");
        }
        // Several at once are listed in one message, sorted.
        let e = parse_command(r#"{"command":"x","name":"R","args":{}}"#).expect_err("refused");
        assert!(e.contains("unknown keys `args`, `name`"), "{e}");
        // `id` is still the accepted alternative to `command`, and `params` still carries them.
        assert_eq!(parse_command(r#"{"id":"edit.undo"}"#).unwrap(), Some(("edit.undo".into(), json!({}))));
        assert_eq!(
            parse_command(r#"{"command":"home.insertSheet","params":{"name":"R"}}"#).unwrap(),
            Some(("home.insertSheet".into(), json!({"name": "R"})))
        );
    }

    /// Root parsing is independent of the filesystem and never starts a server.
    #[test]
    fn mcp_root_arguments_are_independent() {
        for (flags, read, write) in [
            (vec![], None, None),
            (vec!["--automation-read-root", "/selected"], Some("/selected"), None),
            (vec!["--automation-write-root=/selected/out"], None, Some("/selected/out")),
            (vec!["--automation-read-root=/selected", "--automation-write-root", "/selected/out"], Some("/selected"), Some("/selected/out")),
            (vec!["--automation-read-root", "/selected", "--automation-write-root", "/selected"], Some("/selected"), Some("/selected")),
        ] {
            let args: Vec<String> = flags.iter().map(|s| s.to_string()).collect();
            let parsed = mcp_args(&args).unwrap();
            assert_eq!(parsed.opt("automation-read-root"), read);
            assert_eq!(parsed.opt("automation-write-root"), write);
        }
    }

    /// Invalid policy options fail before a backend or process policy is installed.
    #[test]
    fn mcp_root_arguments_reject_alias_and_invalid_combinations() {
        for flags in [
            vec!["--root", "/selected"],
            vec!["--root=/selected"],
            vec!["--automation-read-root", "/selected", "--automation-read-root", "/other"],
            vec!["--automation-write-root=/selected/out", "--automation-write-root=/other"],
            vec!["--automation-read-root", ""],
            vec!["--automation-write-root="],
            vec!["--automation-read-root"],
            vec!["--automation-write-root"],
            vec!["--connect", "7979", "--automation-read-root", "/selected"],
            vec!["--connect", "7979", "--automation-write-root", "/selected/out"],
            // The closed-app choice names one of three, and only plain `mcp` reaches a window.
            vec!["--when-closed", "later"],
            vec!["--when-closed", "launch", "--headless"],
            vec!["--when-closed", "headless", "--in", "book.xlsx"],
            vec!["--connect", "7979", "--headless"],
            vec!["--connect", "7979", "--when-closed", "error"],
            vec!["--headless=yes"],
        ] {
            let args: Vec<String> = flags.iter().map(|s| s.to_string()).collect();
            assert!(mcp_args(&args).is_err(), "{flags:?}");
        }
    }

    #[test]
    fn value_texts() {
        assert_eq!(value_text(&json!(6.0)), "6");
        assert_eq!(value_text(&json!(0.25)), "0.25");
        assert_eq!(value_text(&json!(1e300)), "1e+300");
        assert_eq!(value_text(&json!(-1.5e300)), "-1.5e+300");
        assert_eq!(value_text(&json!(1e-20)), "1e-20");
        assert_eq!(value_text(&json!(1e-300)), "1e-300");
        assert_eq!(value_text(&json!(0.0001)), "0.0001");
        assert_eq!(value_text(&json!(true)), "TRUE");
        assert_eq!(value_text(&json!({"error": "#DIV/0!"})), "#DIV/0!");
        assert_eq!(value_text(&json!([[1.0, 2.0], [3.0, "x"]])), "1\t2\n3\tx");
    }

    #[test]
    fn args_parsing() {
        let v: Vec<String> = ["a", "--range", "A1", "--csv", "--sheet=S"].iter().map(|s| s.to_string()).collect();
        let a = Args::parse(&v, &["range", "sheet"], &["csv"]).unwrap();
        assert_eq!(a.positional, ["a"]);
        assert_eq!(a.opt("range"), Some("A1"));
        assert_eq!(a.opt("sheet"), Some("S"));
        assert!(a.has("csv"));
        assert!(Args::parse(&["--nope".to_string()], &[], &[]).is_err());
        assert!(Args::parse(&["--range".to_string()], &["range"], &[]).is_err());
    }

    #[test]
    fn convert_xlsx_to_pdf_keeps_links() {
        let dir = std::env::temp_dir().join(format!("gridcraft-cli-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("links.xlsx");
        let output = dir.join("links.pdf");
        let mut s = blank();
        s.execute("insert.link", json!({"cell": "A1", "target": "https://example.org"})).unwrap();
        let bytes = gridcraft_engine::io::save_file_bytes(&s.doc().unwrap().wb, input.to_str().unwrap()).unwrap();
        gridcraft_engine::io::write_file(input.to_str().unwrap(), &bytes).unwrap();
        convert(&[input.to_string_lossy().into_owned(), output.to_string_lossy().into_owned()]).unwrap();
        let pdf = std::fs::read(&output).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(pdf.windows(b"/URI (https://example.org)".len()).any(|w| w == b"/URI (https://example.org)"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// CR-008: PDF export/print results surface their warnings through the
    /// same stderr channel as save losses; unrelated commands stay silent.
    #[test]
    fn pdf_export_warnings_are_reported() {
        let value = json!({"warnings": ["picture rejected", 7, "budget"]});
        assert_eq!(warning_lines("file.exportPdf", &value), ["picture rejected", "budget"]);
        assert_eq!(warning_lines("file.print", &value), ["picture rejected", "budget"]);
        assert_eq!(warning_lines("insert.picture", &value), ["picture rejected", "budget"]);
        assert_eq!(warning_lines("file.saveAs", &value), ["picture rejected", "budget"]);
        assert!(warning_lines("sheet.read", &value).is_empty(), "unrelated commands do not echo a warnings field");
        assert!(warning_lines("file.exportPdf", &json!({})).is_empty());
    }

    #[test]
    fn bundled_resolver_marks_family_and_style_mismatches_as_substituted() {
        let resolver = BundledHeadless::new();
        let exact = resolver.resolve(&FontRequest { family: "Ubuntu", weight: 300, italic: false, charset: 1 }).expect("Ubuntu Light");
        assert!(!exact.substituted, "exact family/style match is not substituted");
        let wrong_style = resolver.resolve(&FontRequest { family: "Ubuntu", weight: 700, italic: true, charset: 1 }).expect("fallback face");
        assert!(wrong_style.substituted, "weight/italic mismatch is a substitution");
        assert_eq!(wrong_style.weight, 300.0);
        assert!(!wrong_style.italic);
        let hack = resolver.resolve(&FontRequest { family: "Hack", weight: 400, italic: false, charset: 1 }).expect("Hack Regular");
        assert!(!hack.substituted, "Hack Regular exact match stays unmarked");
        let unknown = resolver.resolve(&FontRequest { family: "NoSuchFamily", weight: 400, italic: false, charset: 1 }).expect("fallback face");
        assert!(unknown.substituted, "unknown family is substituted");
    }

    /// CR-007: an automatic-MCP fallback session (Headless::new plus the
    /// prepare hook mcp() installs) exports a text metafile with the
    /// bundled resolver instead of the no-resolver placeholder.
    #[test]
    fn automatic_mcp_headless_exports_text_metafile_with_bundled_resolver() {
        const TEXT_EMF: &[u8] = include_bytes!("../../../crates/vector/tests/fixtures/text_latin.emf");
        let dir = std::env::temp_dir().join(format!("gridcraft-cli-mcp-headless-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut headless = gridcraft_mcp::Headless::new();
        assert!(headless.session.font_resolver.is_none(), "premise: fallback sessions start resolver-less");
        prepare_bundled(&mut headless).unwrap();
        assert!(headless.session.font_resolver.is_some(), "prepare installs the bundled resolver");
        {
            let wb = std::sync::Arc::make_mut(&mut headless.session.doc_mut().unwrap().wb);
            let id = wb.next_object_id();
            wb.sheet_mut(0).unwrap().images.push(gridcraft_engine::model::Image {
                id,
                anchor: gridcraft_engine::model::Anchor {
                    cell: gridcraft_engine::core::CellRef::new(1, 1),
                    dx: 0.0,
                    dy: 0.0,
                    width: 400.0,
                    height: 300.0,
                    mode: gridcraft_engine::model::AnchorMode::MoveOnly,
                },
                data: std::sync::Arc::new(TEXT_EMF.to_vec()),
                mime: "image/x-emf".into(),
                alt: String::new(),
            });
        }
        let out = dir.join("text.pdf");
        let result = headless.session.execute_headless("file.exportPdf", json!({"path": out.to_str().unwrap()})).expect("exports");
        let warnings = result.get("warnings").and_then(Value::as_array).cloned().unwrap_or_default();
        assert!(
            !warnings.iter().filter_map(Value::as_str).any(|w| w.contains("no font resolver")),
            "prepared session resolves text instead of placeholdering: {warnings:?}"
        );
        assert!(std::fs::read(&out).map(|b| b.starts_with(b"%PDF-")).unwrap_or(false), "PDF written");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
