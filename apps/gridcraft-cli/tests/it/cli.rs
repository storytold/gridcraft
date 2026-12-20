use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_gridcraft-cli"))
}

fn run(args: &[&str]) -> Output {
    bin().args(args).output().expect("run gridcraft-cli")
}

fn ok(args: &[&str]) -> String {
    let o = run(args);
    assert!(o.status.success(), "gridcraft-cli {args:?} failed: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gridcraft-cli-test-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn version_and_usage() {
    assert_eq!(ok(&["--version"]).trim(), format!("gridcraft-cli {}", env!("CARGO_PKG_VERSION")));
    assert_eq!(ok(&["version"]).trim(), format!("gridcraft-cli {}", env!("CARGO_PKG_VERSION")));
    let o = run(&["frobnicate"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("unknown subcommand"));
    let o = run(&[]);
    assert!(!o.status.success());
}

#[test]
fn eval_formulas() {
    assert_eq!(ok(&["eval", "=SUM(1,2,3)"]).trim(), "6");
    assert_eq!(ok(&["eval", "1/4"]).trim(), "0.25");
    assert_eq!(ok(&["eval", "=UPPER(\"abc\")"]).trim(), "ABC");
    assert_eq!(ok(&["eval", "=1/0"]).trim(), "#DIV/0!");
    assert_eq!(ok(&["eval", "=2>1", "--json"]).trim(), "true");
    let o = run(&["eval", "=1", "--in", "/no/such/file.xlsx"]);
    assert!(!o.status.success());
    assert!(!String::from_utf8_lossy(&o.stderr).is_empty());
}

#[test]
fn run_then_cat_and_info_on_sample() {
    let dir = tmpdir("run");
    let book = dir.join("budget.xlsx");
    let book_s = book.to_str().unwrap();
    let script = dir.join("steps.jsonl");
    std::fs::write(
        &script,
        "# steps\n{\"command\":\"cell.set\",\"params\":{\"cell\":\"K2\",\"input\":\"=K1*2\"}}\nhome.bold {\"range\":\"K1:K2\"}\n",
    )
    .unwrap();
    let out = ok(&[
        "run",
        "--sample",
        "budget",
        "--cmd",
        r#"cell.set={"cell":"K1","input":"21"}"#,
        "--script",
        script.to_str().unwrap(),
        "--out",
        book_s,
        "--print",
        "K1:K2",
        "--quiet",
    ]);
    assert_eq!(out.split_whitespace().collect::<Vec<_>>(), ["21", "42"], "{out}");
    assert!(book.exists());

    let table = ok(&["cat", book_s, "--range", "K1:K2"]);
    assert_eq!(table.split_whitespace().collect::<Vec<_>>(), ["21", "42"]);
    let formulas = ok(&["cat", book_s, "--range", "K2", "--formulas"]);
    assert_eq!(formulas.trim(), "=K1*2");
    let whole = ok(&["cat", book_s]);
    assert!(whole.lines().count() > 3, "{whole}");

    let info = ok(&["info", book_s]);
    assert!(info.contains("Budget"), "{info}");
    let json: serde_json::Value = serde_json::from_str(&ok(&["info", book_s, "--json"])).unwrap();
    assert!(json["sheets"][0]["cells"].as_u64().unwrap() > 10);

    // A failing command gives a non-zero exit and names the step.
    let o = run(&["run", "--cmd", "no.such.command"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("no.such.command"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn convert_xlsx_csv_roundtrip() {
    let dir = tmpdir("convert");
    let xlsx = dir.join("in.xlsx");
    let csv = dir.join("out.csv");
    let back = dir.join("back.xlsx");
    ok(&[
        "run",
        "--cmd",
        r#"range.setValues={"range":"A1","values":[["Name","Qty"],["apple",3],["pear, green",4],["total","=SUM(B2:B3)"]]}"#,
        "--out",
        xlsx.to_str().unwrap(),
        "--quiet",
    ]);
    ok(&["convert", xlsx.to_str().unwrap(), csv.to_str().unwrap()]);
    let text = std::fs::read_to_string(&csv).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines, ["Name,Qty", "apple,3", "\"pear, green\",4", "total,7"], "{text}");
    ok(&["convert", csv.to_str().unwrap(), back.to_str().unwrap()]);
    let again = ok(&["cat", back.to_str().unwrap(), "--csv"]);
    assert_eq!(again.lines().collect::<Vec<_>>(), lines);
    let o = run(&["convert", xlsx.to_str().unwrap(), dir.join("x.unknown").to_str().unwrap()]);
    assert!(!o.status.success());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn commands_and_functions() {
    let out = ok(&["commands", "--search", "bold"]);
    assert!(out.contains("home.bold"));
    let v: serde_json::Value = serde_json::from_str(&ok(&["commands", "--json"])).unwrap();
    assert!(v.as_array().unwrap().len() > 100);
    assert!(ok(&["functions", "--search", "vlookup"]).contains("VLOOKUP"));
}

#[test]
fn mcp_over_stdio() {
    // The suite's AI-MCP flag off (an empty flags file): plain `mcp` lets no agent into a window
    // and serves a session without one, whatever this machine's launcher allows.
    let flags = tmpdir("mcp-flags").join("flags.toml");
    std::fs::write(&flags, "").unwrap();
    let mut child = bin()
        .arg("mcp")
        .env("CRAFT_FLAGS_FILE", &flags)
        .env_remove("CRAFT_FLAGS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-06-18"}}}}"#).unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#).unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"evaluate_formula","arguments":{{"formula":"=6*7"}}}}}}"#
        )
        .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "gridcraft");
    assert!(lines[1]["result"]["content"][0]["text"].as_str().unwrap().contains("42"));
}

#[test]
fn check_exit_codes_and_json() {
    let dir = tmpdir("check");
    let book = dir.join("calc.xlsx");
    let book_s = book.to_str().unwrap();
    ok(&["run", "--cmd", r#"cell.set={"cell":"A1","input":"2"}"#, "--cmd", r#"cell.set={"cell":"B1","input":"=A1*3"}"#, "--out", book_s, "--quiet"]);
    // GridCraft's own file: its cached values are its own results, and it round-trips.
    let o = run(&["check", dir.to_str().unwrap()]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(out.contains("1 checked: 1 matched, 0 mismatched"), "{out}");
    let v: serde_json::Value = serde_json::from_str(&ok(&["check", book_s, "--json"])).unwrap();
    assert_eq!(v["schema"], "gridcraft-check/1");
    assert_eq!(v["totals"]["matched"], 1);
    // A file that can't be opened is reported, not fatal, and fails the check.
    let o = run(&["check", book_s, "/no/such/file.xlsx"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("1 failed to open"));
    // Usage errors exit 2.
    assert_eq!(run(&["check"]).status.code(), Some(2));
    assert_eq!(run(&["check", book_s, "--tolerance", "x"]).status.code(), Some(2));
    assert_eq!(run(&["check", book_s, "--bogus"]).status.code(), Some(2));
}

#[test]
fn check_rejects_an_empty_scan() {
    let dir = tmpdir("check-empty");
    std::fs::write(dir.join("notes.txt"), "not a workbook").unwrap();
    std::fs::write(dir.join(".hidden.xlsx"), "ignored").unwrap();
    std::fs::write(dir.join("~$locked.xlsx"), "ignored").unwrap();
    let out = run(&["check", dir.to_str().unwrap(), "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(report["files"][0]["error"].as_str().unwrap().contains("no workbook files"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dax_bind_resolves_model_names_and_measures() {
    let dir = tmpdir("dax-bind");
    let model = dir.join("model.json");
    std::fs::write(
        &model,
        r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}]}],
            "relationships": [],
            "measures": [
                {"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"},
                {"name":"East Sales","formula":"CALCULATE([Total Sales], Sales[Region] = \"East\")","table":"Sales"},
                {"name":"Per Zero","formula":"[Total Sales] / 0","table":"Sales"}
            ]
        }"#,
    )
    .unwrap();
    let model = model.to_str().unwrap();

    let out = ok(&["dax", "bind", "--model", model, "SUM(Sales[Amount])"]);
    assert!(out.contains("Call") && out.contains("Column"), "{out}");
    let out = ok(&["dax", "bind", "--model", model, "--measure", "East Sales"]);
    assert!(out.contains("Measure(") && out.contains("dependencies: Total Sales"), "{out}");

    let o = run(&["dax", "bind", "--model", model, "Sales[Missing]"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("unknown column"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn check_reports_a_depth_limited_scan_while_checking_readable_files() {
    let dir = tmpdir("check-depth");
    let book = dir.join("readable.xlsx");
    ok(&["run", "--out", book.to_str().unwrap(), "--quiet"]);
    let mut deep = dir.clone();
    for _ in 0..34 {
        deep.push("d");
    }
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("skipped.xlsx"), "not reached").unwrap();
    let out = run(&["check", dir.to_str().unwrap(), "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["totals"]["opened"], 1);
    assert!(report["files"].as_array().unwrap().iter().any(|r| r["error"].as_str().is_some_and(|e| e.contains("depth limit"))));
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn a_directory_past_the_depth_limit_is_still_scanned_when_named_as_an_input() {
    let dir = tmpdir("check-depth-named");
    // The first folder past the limit (33 levels down): the scan from the top reports it unreached.
    let mut deep = dir.clone();
    for _ in 0..33 {
        deep.push("d");
    }
    std::fs::create_dir_all(&deep).unwrap();
    ok(&["run", "--out", deep.join("deep.xlsx").to_str().unwrap(), "--quiet"]);
    let out = run(&["check", dir.to_str().unwrap(), deep.to_str().unwrap(), "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    // The first scan reports the subtree it could not reach; the named directory is checked.
    assert_eq!(report["totals"]["opened"], 1, "{report}");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn a_directory_first_reached_at_the_depth_limit_is_completed_when_named_as_an_input() {
    let dir = tmpdir("check-depth-shallower");
    // The 32nd folder is scanned from the top, but its child (and the workbook in it) is past the limit.
    let mut limit = dir.clone();
    for _ in 0..32 {
        limit.push("d");
    }
    let child = limit.join("c");
    std::fs::create_dir_all(&child).unwrap();
    ok(&["run", "--out", limit.join("at_limit.xlsx").to_str().unwrap(), "--quiet"]);
    ok(&["run", "--out", child.join("below.xlsx").to_str().unwrap(), "--quiet"]);
    let out = run(&["check", dir.to_str().unwrap(), limit.to_str().unwrap(), "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    // Named from depth 0 the subtree is read: the workbook below the limit is checked, the one at it only once.
    assert_eq!(report["totals"]["opened"], 2, "{report}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A script line whose parameters are under a key `run` does not read used to run the command
/// with no parameters at all, and the run still exited 0: three mistaken lines made Sheet2,
/// Sheet3 and Sheet4 instead of the named sheets, and nothing said so (#2256).
#[test]
fn a_script_line_with_an_unknown_key_stops_the_run() {
    let dir = tmpdir("script-keys");
    let script = dir.join("s.jsonl");
    let out = dir.join("t.xlsx");
    let write = |lines: &[&str]| std::fs::write(&script, lines.join("\n")).unwrap();

    write(&[r#"{"command":"file.new"}"#, r#"{"command":"home.insertSheet","args":{"name":"Report"}}"#]);
    let o = run(&["run", "--script", script.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success(), "the run must stop: {err}");
    assert!(err.contains("s.jsonl:2"), "it names the line: {err}");
    assert!(err.contains("unknown key `args`"), "and the key: {err}");
    assert!(!out.exists(), "and writes no workbook: {err}");

    // The forms that are read still work, in one script: `params`, `id=json`, and a comment.
    write(&[
        r#"{"command":"file.new"}"#,
        r#"{"command":"home.insertSheet","params":{"name":"Report"}}"#,
        "# a comment",
        r#"home.insertSheet={"name":"Report2"}"#,
    ]);
    let o = run(&["run", "--script", script.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let info = ok(&["info", out.to_str().unwrap()]);
    assert!(info.contains("Report:") && info.contains("Report2:"), "the sheets are named: {info}");
    assert!(!info.contains("Sheet2"), "and no sheet was added with a default name: {info}");

    // The usage text says what a line looks like, which is how this was found.
    let usage = String::from_utf8_lossy(&run(&[]).stderr).into_owned() + &String::from_utf8_lossy(&run(&["--help"]).stdout);
    assert!(usage.contains(r#"{"command": "id", "params": {…}}"#), "{usage}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dax_eval_model_rows_and_measures() {
    let dir = tmpdir("dax-eval");
    let model = dir.join("model.json");
    std::fs::write(
        &model,
        r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],
                        "rows":[["East",10],["West",20],["East",30]]}],
            "relationships": [],
            "measures": [
                {"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"},
                {"name":"East Sales","formula":"CALCULATE([Total Sales], Sales[Region] = \"East\")","table":"Sales"},
                {"name":"Per Zero","formula":"[Total Sales] / 0","table":"Sales"}
            ]
        }"#,
    )
    .unwrap();
    let model = model.to_str().unwrap();

    assert_eq!(ok(&["dax", "eval", "--model", model, "SUM(Sales[Amount])"]).trim(), "60.0");
    assert_eq!(ok(&["dax", "eval", "--model", model, "--measure", "East Sales"]).trim(), "40.0");
    let table = ok(&["dax", "eval", "--model", model, "--table", "FILTER(Sales, Sales[Amount] > 10)"]);
    assert!(table.contains("\"columns\"") && table.contains("West"), "{table}");
    let pivot = ok(&["dax", "pivot", "--model", model, "--measure", "Total Sales", "--rows", "Sales[Region]"]);
    assert!(pivot.contains("East") && pivot.contains("40.0") && pivot.contains("West"), "{pivot}");
    // A surplus positional would otherwise be dropped, grouping by fewer fields than asked.
    let o = run(&["dax", "pivot", "--model", model, "--measure", "Total Sales", "--rows", "Sales[Region]", "Sales[Amount]"]);
    assert_eq!(o.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("unexpected argument `Sales[Amount]`"), "{stderr}");

    // JSON has no infinity, so a non-finite result must not print as `null` — that is BLANK.
    let o = run(&["dax", "eval", "--model", model, "5 / 0"]);
    assert_eq!(o.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("not a finite number"), "{stderr}");
    let o = run(&["dax", "pivot", "--model", model, "--measure", "Per Zero", "--rows", "Sales[Region]"]);
    assert_eq!(o.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("not a finite number"), "{stderr}");
    // BLANK keeps its `null` rendering.
    assert_eq!(ok(&["dax", "eval", "--model", model, "BLANK()"]).trim(), "null");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dax_pivot_splits_only_on_separating_commas() {
    let dir = tmpdir("dax-pivot-fields");
    let model = dir.join("model.json");
    std::fs::write(
        &model,
        r#"{
            "tables": [{"name":"Sales, EU","columns":[{"name":"Last, First"},{"name":"Amount"},{"name":"A]B"},{"name":"A[B,C]"}],
                        "rows":[["Ada, Lovelace",10,"x","p"],["Alan, Turing",20,"y","q"]]}],
            "relationships": [],
            "measures": [{"name":"Total","formula":"SUM('Sales, EU'[Amount])","table":"Sales, EU"}]
        }"#,
    )
    .unwrap();
    let model = model.to_str().unwrap();

    // The comma inside the quoted table name and the one inside the bracketed column name belong to
    // the reference; only the comma between the two fields separates them.
    let pivot = ok(&["dax", "pivot", "--model", model, "--measure", "Total", "--rows", "'Sales, EU'[Last, First], 'Sales, EU'[Amount]"]);
    assert!(pivot.contains("\"Last, First\"") && pivot.contains("\"Amount\"") && pivot.contains("Ada, Lovelace"), "{pivot}");

    // `--columns` splits the same way.
    let pivot =
        ok(&["dax", "pivot", "--model", model, "--measure", "Total", "--rows", "'Sales, EU'[Last, First]", "--columns", "'Sales, EU'[Amount]"]);
    assert!(pivot.contains("Ada, Lovelace") && pivot.contains("10.0"), "{pivot}");

    // A doubled bracket inside the column name is an escape, not the end of the reference.
    let pivot = ok(&["dax", "pivot", "--model", model, "--measure", "Total", "--rows", "'Sales, EU'[A]]B]"]);
    assert!(pivot.contains("\"A]B\""), "{pivot}");
    // An opening `[` inside a bracketed column name is literal too: the lexer only ends the name at
    // an unescaped `]`, so the `]` inside `A[B,C]` is doubled and the reference closes with three
    // brackets — the comma after it still separates two fields, on `--rows` and `--columns`.
    let pivot = ok(&["dax", "pivot", "--model", model, "--measure", "Total", "--rows", "'Sales, EU'[A[B,C]]], 'Sales, EU'[Amount]"]);
    assert!(pivot.contains("\"A[B,C]\"") && pivot.contains("\"Amount\""), "{pivot}");
    // A `--columns` reference splits the same way: the column groups are the field's values.
    let pivot =
        ok(&["dax", "pivot", "--model", model, "--measure", "Total", "--rows", "'Sales, EU'[Last, First]", "--columns", "'Sales, EU'[A[B,C]]]"]);
    assert!(pivot.contains("\"p\"") && pivot.contains("\"q\"") && pivot.contains("Ada, Lovelace"), "{pivot}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dax_measures_refuses_to_publish_a_package_whose_model_the_reader_drops() {
    const SCRIPT: &str = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CALCULATE;</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
    let dir = tmpdir("dax-measures-refusal");
    let book = dir.join("book.xlsx");
    // A Strict Open XML workbook keeps no unmodelled content, so the receiving reader drops the
    // model and refuses to save it; the rewrite must not publish it.
    std::fs::write(&book, strict_workbook_with_model(&model_item_data(SCRIPT))).unwrap();
    let measures_json = dir.join("measures.json");
    std::fs::write(&measures_json, r#"[{"table":"Sales","name":"Total","formula":"SUM(Sales[Amount])","format":"0.00"}]"#).unwrap();
    let out = dir.join("out.xlsx");
    let o = run(&["dax", "measures", "--file", book.to_str().unwrap(), "--write", measures_json.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("can't publish the rewritten workbook"), "{stderr}");
    assert!(!out.exists(), "a refused workbook must not be published");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dax_measures_binds_to_the_declared_model_part() {
    const CANONICAL: &str = r#"<Load xmlns="http://schemas.microsoft.com/analysisservices/2003/engine"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CREATE MEASURE 'Sales'[Canonical] = 1;</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>"#;
    const MIRRORED: &str = r#"<Load xmlns="http://schemas.microsoft.com/analysisservices/2003/engine"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CREATE MEASURE 'Sales'[Mirrored] = 2;</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>"#;
    let dir = tmpdir("dax-measures-declared-part");
    let book = dir.join("book.xlsx");
    let canonical = model_item_data(CANONICAL);
    let mirrored = model_item_data(MIRRORED);
    // The canonical entry exists with its own model, but the workbook's powerPivotData relationship
    // selects xl/model/mirror.data: the command must list and rewrite the declared part.
    std::fs::write(
        &book,
        workbook_with_model_entries("model/mirror.data", &[("xl/model/item.data", &canonical), ("xl/model/mirror.data", &mirrored)], false),
    )
    .unwrap();
    let book_s = book.to_str().unwrap();
    let listed = ok(&["dax", "measures", "--file", book_s]);
    assert!(listed.contains("Mirrored") && !listed.contains("Canonical"), "{listed}");

    let measures_json = dir.join("measures.json");
    std::fs::write(&measures_json, r#"[{"table":"Sales","name":"Total","formula":"SUM(Sales[Amount])","format":"0.00"}]"#).unwrap();
    let out = dir.join("out.xlsx");
    ok(&["dax", "measures", "--file", book_s, "--write", measures_json.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    let written = std::fs::read(&out).unwrap();
    assert_eq!(zip_entry(&written, "xl/model/item.data"), canonical, "the undeclared canonical entry is untouched");
    let declared = zip_entry(&written, "xl/model/mirror.data");
    assert_ne!(declared, mirrored, "the declared part was rewritten");
    let after = ok(&["dax", "measures", "--file", out.to_str().unwrap()]);
    assert!(after.contains("Total") && !after.contains("Mirrored") && !after.contains("Canonical"), "{after}");

    // A declared part that is missing from the package is refused instead of reading the canonical entry.
    let missing = dir.join("missing.xlsx");
    std::fs::write(&missing, workbook_with_model_entries("model/missing.data", &[("xl/model/item.data", &canonical)], false)).unwrap();
    let o = run(&["dax", "measures", "--file", missing.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("xl/model/missing.data") && stderr.contains("missing"), "{stderr}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dax_measures_refuses_oversized_inputs_before_reading_them() {
    const SCRIPT: &str = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CALCULATE;</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
    let dir = tmpdir("dax-measures-oversized");
    let book = dir.join("book.xlsx");
    std::fs::write(&book, workbook_with_model(&model_item_data(SCRIPT))).unwrap();
    let measures_json = dir.join("measures.json");
    std::fs::write(&measures_json, r#"[{"table":"Sales","name":"Total","formula":"SUM(Sales[Amount])"}]"#).unwrap();
    let out = dir.join("out.xlsx");

    // An oversized workbook is refused from its metadata, before any read opens the archive.
    let huge_book = dir.join("huge.xlsx");
    let file = std::fs::File::create(&huge_book).unwrap();
    file.set_len(2 * 1024 * 1024 * 1024 + 1).unwrap();
    drop(file);
    let o =
        run(&["dax", "measures", "--file", huge_book.to_str().unwrap(), "--write", measures_json.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("larger than"), "{stderr}");
    assert!(!out.exists());

    // An oversized measures JSON is refused the same way, before decoding it.
    let huge_json = dir.join("huge.json");
    let file = std::fs::File::create(&huge_json).unwrap();
    file.set_len(2 * 1024 * 1024 * 1024 + 1).unwrap();
    drop(file);
    let o = run(&["dax", "measures", "--file", book.to_str().unwrap(), "--write", huge_json.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("larger than"), "{stderr}");
    assert!(!out.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dax_format_parse_and_errors() {
    assert_eq!(ok(&["dax", "format", "1 + 2 * 3"]).trim(), "1 + 2 * 3");
    assert_eq!(ok(&["dax", "format", "(1 + 2) * 3"]).trim(), "(1 + 2) * 3");
    assert_eq!(ok(&["dax", "format", "-2 ^ 2"]).trim(), "-2 ^ 2");
    assert!(ok(&["dax", "parse", "1 + 2 * 3"]).contains("Binary"));

    assert_eq!(ok(&["dax", "format", "'Sales'[Amount] + 1"]).trim(), "'Sales'[Amount] + 1");
    assert!(ok(&["dax", "parse", "'It''s'[A]]B]"]).contains("It's"));

    let query = ok(&["dax", "format", "EVALUATE SUM('Sales'[Amount])"]);
    assert_eq!(query.trim(), "EVALUATE SUM('Sales'[Amount])");
    assert!(ok(&["dax", "parse", "EVALUATE 1"]).contains("Query"));

    let define = ok(&["dax", "format", "DEFINE MEASURE Sales[M] = 1 VAR X = 2 EVALUATE Sales ORDER BY [M] DESC START AT 0"]);
    assert_eq!(define.trim(), "DEFINE\n    MEASURE Sales[M] = 1\n    VAR X = 2\nEVALUATE Sales\nORDER BY\n    [M] DESC\nSTART AT 0");
    assert!(ok(&["dax", "parse", "DEFINE MEASURE Sales[M] = 1 EVALUATE Sales"]).contains("Measure"));

    let o = run(&["dax", "format", "DEFINE MEASURE Sales[M] = 1"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("EVALUATE"));

    let o = run(&["dax", "parse", "1 +"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("expected expression"));
    let o = run(&["dax", "format", "EVALUATE 1 +"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("end of input"));

    let dir = tmpdir("dax");
    let file = dir.join("expr.dax");
    std::fs::write(&file, "1 + 2 * 3").unwrap();
    assert_eq!(ok(&["dax", "format", "--file", file.to_str().unwrap()]).trim(), "1 + 2 * 3");
    let _ = std::fs::remove_dir_all(dir);

    // `dax measures` reads every input from options; a positional must not be silently dropped.
    let o = run(&["dax", "measures", "--file", "/no/such/workbook.xlsx", "surplus"]);
    assert_eq!(o.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("unexpected argument `surplus`"), "{stderr}");

    let mut child = bin().args(["dax", "format"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.as_mut().unwrap().write_all(b"1 + 2 * 3").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "1 + 2 * 3");
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// Builds a minimal `xl/model/item.data` stream holding one MDX script.
///
/// `dax measures` only reads that container, so the tests need one without an Excel-written
/// workbook behind it: a page of header metadata, the script itself, then the page-aligned virtual
/// directory that indexes it. `ErrorCode` and `ApplyCompression` are off, so the embedded file is
/// stored verbatim and needs no CRC trailer.
fn model_item_data(script: &str) -> Vec<u8> {
    const PAGE: usize = 4096;
    const SIGNATURE: &str = "STREAM_STORAGE_SIGNATURE_)!@#$%^&*(";
    let script_offset = PAGE;
    let vdir_offset = (script_offset + script.len()).next_multiple_of(PAGE);
    let vdir_xml = format!(
        "<VirtualDirectory><BackupFile><Path>SCRIPT</Path><Size>{}</Size><m_cbOffsetHeader>{script_offset}</m_cbOffsetHeader><Delete>false</Delete><CreatedTimestamp>0</CreatedTimestamp><Access>0</Access><LastWriteTime>0</LastWriteTime></BackupFile></VirtualDirectory>",
        script.len()
    );
    let vdir_bytes = utf16(&vdir_xml);
    let header_xml = format!(
        "<BackupLog><ErrorCode>false</ErrorCode><ApplyCompression>false</ApplyCompression><m_cbOffsetData>{PAGE}</m_cbOffsetData><m_cbOffsetHeader>{vdir_offset}</m_cbOffsetHeader><DataSize>{}</DataSize><Files>1</Files></BackupLog>",
        vdir_bytes.len()
    );
    let header_bytes = utf16(&header_xml);
    assert!(72 + header_bytes.len() <= PAGE, "header must fit in one page");
    let mut bytes = Vec::with_capacity(vdir_offset + vdir_bytes.len());
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    bytes.extend_from_slice(&utf16(SIGNATURE));
    bytes.extend_from_slice(&header_bytes);
    bytes.resize(PAGE, 0);
    bytes.extend_from_slice(script.as_bytes());
    bytes.resize(vdir_offset, 0);
    bytes.extend_from_slice(&vdir_bytes);
    bytes
}

/// Wraps a model stream in a small one-sheet workbook whose `powerPivotData` relationship points
/// at `xl/model/item.data`, the entry `dax measures` reads and rewrites.
fn workbook_with_model(item_data: &[u8]) -> Vec<u8> {
    workbook_with_model_entries("model/item.data", &[("xl/model/item.data", item_data)], false)
}

/// A Strict Open XML workbook (its package relationships use the Strict namespace), whose reader
/// keeps no unmodelled content: the Data Model is dropped and saving must refuse.
fn strict_workbook_with_model(item_data: &[u8]) -> Vec<u8> {
    workbook_with_model_entries("model/item.data", &[("xl/model/item.data", item_data)], true)
}

/// A small one-sheet workbook declaring `target` as its Data Model, with `entries` as package parts.
fn workbook_with_model_entries(target: &str, entries: &[(&str, &[u8])], strict: bool) -> Vec<u8> {
    let rel = format!(
        r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/powerPivotData" Target="{target}"/>"#
    );
    let ct = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="data" ContentType="application/vnd.openxmlformats-officedocument.model+data"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;
    let wb = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let root_rels = if strict {
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/><Relationship Id="rId2" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
    } else {
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
    };
    let rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>{rel}</Relationships>"#
    );
    let sheet = r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ] {
        writer.start_file(name, SimpleFileOptions::default()).unwrap();
        writer.write_all(bytes).unwrap();
    }
    for (name, bytes) in entries {
        writer.start_file(*name, SimpleFileOptions::default()).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn zip_entry(bytes: &[u8], name: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut entry = archive.by_name(name).unwrap();
    let mut out = Vec::new();
    entry.read_to_end(&mut out).unwrap();
    out
}

#[test]
fn dax_measures_requires_write_for_out_and_rewrites_the_model() {
    const SCRIPT: &str = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CALCULATE;</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
    let dir = tmpdir("dax-measures");
    let book = dir.join("book.xlsx");
    std::fs::write(&book, workbook_with_model(&model_item_data(SCRIPT))).unwrap();
    let book_s = book.to_str().unwrap();
    let out = dir.join("out.xlsx");
    let out_s = out.to_str().unwrap();

    // Without `--write` the command only reports the current measures; a model with none is `[]`.
    assert_eq!(ok(&["dax", "measures", "--file", book_s]).trim(), "[]");

    // `--out` without `--write` would be silently ignored: the command would print the measures,
    // report success and never create the requested file.
    let o = run(&["dax", "measures", "--file", book_s, "--out", out_s]);
    assert_eq!(o.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("dax measures --out needs --write"), "{stderr}");
    assert!(!out.exists(), "rejected --out must not create the workbook");

    // `--write` without `--out` keeps naming the missing half of the pair.
    let measures_json = dir.join("measures.json");
    std::fs::write(&measures_json, r#"[{"table":"Sales","name":"Total","formula":"SUM(Sales[Amount])","format":"0.00"}]"#).unwrap();
    let o = run(&["dax", "measures", "--file", book_s, "--write", measures_json.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("dax measures --write needs --out"), "{stderr}");

    // The documented pair rewrites the measures into `--out`.
    ok(&["dax", "measures", "--file", book_s, "--write", measures_json.to_str().unwrap(), "--out", out_s]);
    let written = ok(&["dax", "measures", "--file", out_s]);
    assert!(written.contains("\"name\": \"Total\"") && written.contains("SUM(Sales[Amount])"), "{written}");
    // `--file` is only read: the source workbook still holds no measures.
    assert_eq!(ok(&["dax", "measures", "--file", book_s]).trim(), "[]");

    let _ = std::fs::remove_dir_all(dir);
}
