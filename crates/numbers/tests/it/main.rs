//! Integration tests for the `.numbers` reader.
//!
//! The document fixtures are authored for the GridCraft project with Apple
//! Numbers (see ATTRIBUTION.md); each one is pinned with its own
//! environment variable naming its exact file — `GRIDCRAFT_NUMBERS_A`,
//! `GRIDCRAFT_NUMBERS_L_AMP`, `GRIDCRAFT_NUMBERS_WIDE_256COL`,
//! `GRIDCRAFT_NUMBERS_E_DURCYR`, `GRIDCRAFT_NUMBERS_FMT_FORMATS`. A variable
//! that is not set skips its fixture test with a printed reason; a variable
//! that is set but does not name a readable file fails the run, so a missing
//! corpus can never masquerade as a passing suite. The hand-built packages
//! below (items: no index, over-long varint, garbage) need no fixture.

use gridcraft_numbers::{Cell, CellValue, Error, Guard, Refusal, read_numbers};

/// Every document that has a test below, with the variable pinning its file.
fn fixture(var: &str) -> Option<Vec<u8>> {
    // `var_os`, not `var`: a configured path is a path, and a path whose
    // bytes are not valid UTF-8 is still configured — it must reach the
    // file read and fail there, never be re-labelled "not configured".
    let path = match std::env::var_os(var) {
        Some(path) => path,
        None => {
            eprintln!("skipping {var}: not configured");
            return None;
        }
    };
    Some(load_pinned(var, std::path::Path::new(&path)))
}

/// A configured path that cannot be read is a hard failure, never a skip.
fn load_pinned(var: &str, path: &std::path::Path) -> Vec<u8> {
    match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => panic!("{var} is set to {} but the file cannot be read: {error}", path.display()),
    }
}

fn tables_one(document: &gridcraft_numbers::Document) -> &gridcraft_numbers::Table {
    assert_eq!(document.tables().len(), 1, "the fixture holds one table");
    &document.tables()[0]
}

#[test]
fn ledger_fixture_decodes_end_to_end() {
    let bytes = match fixture("GRIDCRAFT_NUMBERS_A") {
        Some(bytes) => bytes,
        None => return,
    };
    let document = read_numbers(&bytes).expect("the ledger fixture reads");
    let table = tables_one(&document);

    // Row 0 is the header: three text cells resolved through the table's
    // string list, each carrying its two opaque tail slots.
    for (column, text) in ["Item", "Cost", "When"].iter().enumerate() {
        let cell = table.cell(0, column as u16).unwrap();
        assert_eq!(cell.value, CellValue::Text((*text).into()), "row 0 column {column}");
        assert_eq!(cell.tail_u32s.len(), 2, "a stored text cell carries two tail slots");
    }

    // Numbers decode exactly (rule 28: exact decimals, not floats): the
    // fixture's column 1 steps 3, 4.5, 6, … and reaches 75 at row 49.
    let CellValue::Number(cost) = table.cell(49, 1).unwrap().value else { panic!("a number cell") };
    assert_eq!((cost.coefficient, cost.exponent, cost.negative), (75, 0, false));
    let CellValue::Number(mid) = table.cell(2, 1).unwrap().value else { panic!("a number cell") };
    assert_eq!((mid.coefficient, mid.exponent), (45, -1));
    assert_eq!(cost.to_f64(), 75.0);
    assert_eq!(mid.to_f64(), 4.5);

    // Dates convert through chrono: column 2 runs one day per row from
    // 2026-11-26, and row 49 sits 48 days after row 1.
    for row in 0..5u32 {
        let CellValue::Date(date) = table.cell(row + 1, 2).unwrap().value else { panic!("a date cell") };
        let utc = date.to_utc().unwrap();
        let day =
            chrono::NaiveDate::from_ymd_opt(2026, 11, 26).expect("a real date").checked_add_days(chrono::Days::new(row as u64)).expect("in range");
        assert_eq!(utc.date_naive(), day, "row {} carries {}", row + 1, day);
    }
    let CellValue::Date(first) = table.cell(1, 2).unwrap().value else { panic!("a date cell") };
    let CellValue::Date(last) = table.cell(49, 2).unwrap().value else { panic!("a date cell") };
    assert_eq!((last.seconds - first.seconds) / 86_400.0, 48.0, "row 49 is 48 days after row 1");

    // Row 49 and 256 hold the labels the fixture authors typed; the table
    // spans both tiles; the read itself proves §17's sizing rule, because
    // the row gate accepts exactly max(255, columns) = 255 slots per row.
    assert_eq!(table.cell(49, 0).unwrap().value, CellValue::Text("Row 50".into()));
    assert_eq!(table.cell(256, 0).unwrap().value, CellValue::Text("Row 257".into()));
    assert_eq!(table.used_rows(), 300);
    // §17: the declared column count, not the slot floor, is the table's
    // width. Columns at or past 3 leave the table — slot array or not.
    assert_eq!(table.columns(), 3, "the ledger table declares 3 columns while its rows hold 255 slots");
    for column in [3u16, 10, 254] {
        let error = table.cell(0, column).err();
        assert!(
            matches!(error, Some(Error::Guard(Guard::ColumnBeyondTable { requested, columns: 3, .. })) if requested == column),
            "column {column} of a 3-column table is beyond the table, got {error:?}"
        );
    }

    let cells: Vec<(u32, u16, Result<Cell, Error>)> = table.cells().collect();
    assert!(cells.len() >= 150, "the sweep finds the stored cells ({} found)", cells.len());
    let refusals: Vec<_> = cells.iter().filter(|(_, _, cell)| cell.is_err()).collect();
    assert!(refusals.is_empty(), "the ledger holds no refusals: {refusals:?}");
}

#[test]
fn amp_fixture_refuses_the_computed_cell_by_name() {
    let bytes = match fixture("GRIDCRAFT_NUMBERS_L_AMP") {
        Some(bytes) => bytes,
        None => return,
    };
    let document = read_numbers(&bytes).expect("the ampersand fixture reads");
    let table = tables_one(&document);
    assert_eq!(table.identifier(), 905_336);
    assert_eq!(table.cell(0, 0).unwrap().value, CellValue::Text("case".into()));
    assert_eq!(table.cell(3, 0).unwrap().value, CellValue::Text("amp".into()));

    let cells: Vec<_> = table.cells().collect();
    let formula: Vec<_> = cells.iter().filter(|(_, _, cell)| matches!(cell, Err(Error::Refusal(Refusal::FormulaCell { .. })))).collect();
    assert_eq!(formula.len(), 1, "one computed cell, found {formula:?}");
    let (row, column, error) = &formula[0];
    assert_eq!(*row, 3, "the computed cell sits in sheet row 3");
    assert_eq!(*column, 1, "the `=\"a\"&\"b\"` result sits in column 1");
    let Some(Error::Refusal(refusal)) = error.as_ref().err() else { panic!("a refusal") };
    assert_eq!(refusal, &Refusal::FormulaCell { kind: 3, flag: 0x12, entry: Some(2) }, "the refusal reports the record facts of column {column}");

    let other_errors: Vec<_> =
        cells.iter().filter(|(_, _, cell)| cell.is_err() && !matches!(cell, Err(Error::Refusal(Refusal::FormulaCell { .. })))).collect();
    assert!(other_errors.is_empty(), "no other failures: {other_errors:?}");
}

#[test]
fn wide_column_fixture_reads_with_its_measured_width() {
    let bytes = match fixture("GRIDCRAFT_NUMBERS_WIDE_256COL") {
        Some(bytes) => bytes,
        None => return,
    };
    let document = read_numbers(&bytes).expect("the 256-column fixture reads");
    let table = tables_one(&document);
    assert_eq!(table.columns(), 256, "the table is as wide as the slot table states");
    assert_eq!(table.used_rows(), 5);

    // Column 1 reads as well as column 0: the row states its slots in words,
    // and the scaled offsets land on the real record starts.
    let CellValue::Number(first) = table.cell(0, 0).unwrap().value else { panic!("a number cell") };
    let CellValue::Number(second) = table.cell(0, 1).unwrap().value else { panic!("a number cell") };
    assert_eq!(second.to_f64() - first.to_f64(), 1.0, "consecutive columns step by one");
    let CellValue::Number(corner) = table.cell(4, 255).unwrap().value else { panic!("a number cell") };
    assert_eq!(corner.coefficient, 5256, "the far corner of the grid reads");

    // Everything `columns()` reports is addressable through `cell`.
    for column in 0..table.columns() {
        assert!(table.cell(4, column as u16).is_ok(), "column {column} of the last row is addressable");
    }
    assert_eq!(table.cells().count(), 256 * 5, "every stored cell of the grid is swept");
}

#[test]
fn dates_beyond_the_kind_two_gate_read_as_dates() {
    // Five measured date records carry byte 4 = `02` — the byte that makes a
    // kind 2 record the euro currency footprint. The gate holds to kind 2,
    // so these cells read, and the duration neighbours still refuse.
    let bytes = match fixture("GRIDCRAFT_NUMBERS_E_DURCYR") {
        Some(bytes) => bytes,
        None => return,
    };
    let document = read_numbers(&bytes).expect("the duration/date fixture reads");
    let table = tables_one(&document);

    let CellValue::Date(d1) = table.cell(9, 1).unwrap().value else { panic!("d1 is a date") };
    let CellValue::Date(d2) = table.cell(10, 1).unwrap().value else { panic!("d2 is a date") };
    assert_eq!(d1.to_utc().map(|t| t.format("%Y-%m-%d").to_string()), Some("2023-03-15".to_string()));
    assert_eq!((d2.seconds - d1.seconds) / 86_400.0, 10.0, "d2 is exactly ten days after d1");

    // The two duration cells are kind 7: refused by name, never a Date.
    for row in [8u32, 11] {
        let error = table.cell(row, 1).err();
        assert!(matches!(error, Some(Error::Refusal(Refusal::DurationCell))), "row {row} stays a duration refusal, got {error:?}");
    }

    // The formatted-date fixture reads in its own test below: a fixture
    // test must not depend on another fixture variable being set.
}

#[test]
fn formatted_dates_read_as_the_same_instant_and_byte_ten_refuses() {
    // Each fixture runs when its own variable is set — one variable, one
    // early return, never two fixtures chained through one test.
    let bytes = match fixture("GRIDCRAFT_NUMBERS_FMT_FORMATS") {
        Some(bytes) => bytes,
        None => return,
    };
    let document = read_numbers(&bytes).expect("the formats fixture reads");
    let table = tables_one(&document);
    let CellValue::Date(reference) = table.cell(8, 1).unwrap().value else { panic!("fmt09 is a date") };
    let reference_utc = reference.to_utc().map(|t| t.to_rfc3339());
    assert_eq!(reference_utc.as_deref(), Some("1903-05-18T12:00:00+00:00"));
    for row in 9..=11u32 {
        let CellValue::Date(same) = table.cell(row, 1).unwrap().value else { panic!("fmt{} is a date", row + 1) };
        assert_eq!(same.to_utc().map(|t| t.to_rfc3339()), reference_utc, "row {row} formats the same instant");
    }
    let error = table.cell(7, 1).err();
    assert!(matches!(error, Some(Error::Refusal(Refusal::UnprovenHeaderByte { at: 10, value: 0x10 }))), "the byte-10 cell refuses, got {error:?}");
}

#[test]
fn sheets_refuse_rather_than_claim_an_unproven_model() {
    for (name, var) in [("A.numbers", "GRIDCRAFT_NUMBERS_A"), ("L_amp.numbers", "GRIDCRAFT_NUMBERS_L_AMP")] {
        let Some(bytes) = fixture(var) else { continue };
        let document = read_numbers(&bytes).expect("the fixture reads");
        let error = document.sheets().err();
        assert!(matches!(error, Some(Error::Guard(Guard::SheetsUnproven))), "{name}: sheets must refuse, got {error:?}");
    }
}

#[test]
#[should_panic(expected = "but the file cannot be read")]
fn a_configured_missing_fixture_panics_rather_than_skipping() {
    // `should_panic` isolates this test's own panic; replacing the
    // process-wide hook would silence a concurrent test's real failure.
    load_pinned("GRIDCRAFT_NUMBERS_TEST_MISSING", std::path::Path::new("/nonexistent/fixture.numbers"));
}

/// A path that is not a Unicode string, built with the platform's own
/// representation: raw bytes on Unix, an unpaired surrogate on Windows
/// (`OsString` there is WTF-16, so one lone surrogate makes the value not
/// valid Unicode). `var` would report either as `NotUnicode` and let the
/// loader skip a configured path, so both must reach the file read and
/// fail there. The pair below runs on BOTH platforms a run can happen on;
/// it is absent only where an environment value cannot be non-Unicode at
/// all. The check never exists in a build that silently skips it.
#[cfg(unix)]
fn non_unicode_path() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(b"/nonexistent/not-utf8-\xff.numbers".to_vec())
}

#[cfg(windows)]
fn non_unicode_path() -> std::ffi::OsString {
    use std::os::windows::ffi::OsStringExt;
    let mut wide: Vec<u16> = "/nonexistent/not-utf8-".encode_utf16().collect();
    wide.push(0xD800); // a lone high surrogate: no character, not Unicode
    wide.extend(".numbers".encode_utf16());
    std::ffi::OsString::from_wide(&wide)
}

#[cfg(any(unix, windows))]
#[test]
fn a_configured_non_unicode_path_reaches_the_file_read() {
    // `set_var` is unsafe and the crate forbids unsafe, so the variable
    // is set on a child process of this same binary, which runs the
    // loader through the child test below.
    use std::process::Command;
    let child = Command::new(std::env::current_exe().expect("the test binary locates itself"))
        .arg("--exact")
        .arg("non_unicode_child_loads_its_configured_path")
        .arg("--nocapture")
        .env("GRIDCRAFT_NUMBERS_NON_UNICODE", non_unicode_path())
        .output()
        .expect("the child test runs");
    let stderr = String::from_utf8_lossy(&child.stderr);
    assert!(!child.status.success(), "the child must fail the run, not skip; it said: {stderr}");
    assert!(stderr.contains("but the file cannot be read"), "the failure must name the read, not a skip: {stderr}");
}

#[cfg(any(unix, windows))]
#[test]
fn non_unicode_child_loads_its_configured_path() {
    // Runs standalone as a no-op when the variable is unset (the loader
    // skips an unset variable), and as the child of the parent test with
    // the configured non-UTF-8 path. No `#[ignore]`: libtest does not
    // select ignored tests even under `--exact`.
    fixture("GRIDCRAFT_NUMBERS_NON_UNICODE");
}

#[test]
fn a_package_without_an_index_part_is_refused() {
    // A zip that opens cleanly but holds no `Index/*.iwa` is not a document
    // this reader can vouch for: zero tables is only legitimate when an
    // index part was there to be empty (`J1.numbers` proves that shape).
    let readme = stored_zip(&[("readme.txt", b"not a numbers file".as_slice())]);
    let error = read_numbers(&readme).err();
    assert!(matches!(error, Some(Error::Guard(Guard::NoIndexParts))), "a readme-only zip refuses, got {error:?}");
    // The empty archive: the 22-byte end-of-central-directory record alone.
    let empty = read_numbers(b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0").err();
    assert!(matches!(empty, Some(Error::Guard(Guard::NoIndexParts))), "an empty zip refuses, got {empty:?}");
}

#[test]
fn an_over_long_varint_part_never_reads_as_an_empty_document() {
    // `80` nine times then `02`: a length varint that over-shifts past the
    // u64 width. Decoding it to zero would turn the chunk into an empty
    // block, the part into no objects, and the package into a document with
    // zero tables — an `Ok` reading of a hostile fourteen-byte part.
    let mut part = vec![0x00, 10, 0x00, 0x00];
    part.extend_from_slice(&[0x80; 9]);
    part.push(0x02);
    let package = stored_zip(&[("Index/Broken.iwa", part.as_slice())]);
    let outcome = read_numbers(&package);
    // The decoder unit test proves the varint refusal exists; only a
    // package-level match proves the stream reader propagates it instead
    // of dropping the chunk — a dropped chunk would answer `IndexEmpty`,
    // which a bare `is_err` would accept.
    let error = outcome.err();
    assert!(
        matches!(error, Some(Error::Format(gridcraft_numbers::FormatError::Snappy { .. }))),
        "the Snappy error must reach the caller, not an empty-document excuse: {error:?}"
    );
}

#[test]
fn truncation_and_mutation_sweeps_never_panic() {
    // Garbage in, typed errors out.
    for bytes in [&b"".to_vec()[..], b"PK", b"PK\x03\x04 not really", &[0u8; 64][..], &[0x50, 0x4b, 0x05, 0x06, 0xff, 0xff, 0xff, 0xff][..]] {
        assert!(read_numbers(bytes).is_err(), "rejected: {bytes:?}");
    }
    let Some(ledger) = fixture("GRIDCRAFT_NUMBERS_A") else { return };

    // Every proper prefix of the ledger file is an error: a zip missing its
    // end-of-central-directory cannot read, and reading one would mean the
    // gates pass on half a package.
    let mut cuts = 0usize;
    for cut in (0..ledger.len()).step_by(251).chain(0..ledger.len().min(512)) {
        assert!(read_numbers(&ledger[..cut]).is_err(), "the {cut}-byte prefix of the ledger is not a document");
        cuts += 1;
    }

    // Single-byte flips across the package: never a panic. A flip in entry
    // data changes the CRC and must refuse (the container verifies every
    // stored entry); an Ok reading is only honest where the flip landed in a
    // field the reader provably does not consult — the DOS timestamp, a name
    // letter — so every Ok mutation must carry the unchanged document: the
    // reader may never silently lose content.
    let baseline = read_numbers(&ledger).expect("the unmutated ledger reads");
    let base_cell = baseline.tables()[0].cell(0, 0).unwrap().value;
    let (base_rows, base_columns) = (baseline.tables()[0].used_rows(), baseline.tables()[0].columns());
    let mut flips = 0usize;
    let mut mutated_ok = 0usize;
    for i in (0..ledger.len()).step_by(96).chain(0..ledger.len().min(1024)) {
        let mut broken = ledger.clone();
        broken[i] ^= 0x01;
        if let Ok(document) = read_numbers(&broken) {
            let table = &document.tables()[0];
            assert_eq!(table.used_rows(), base_rows, "flip {i} still read: it must not change the rows");
            assert_eq!(table.columns(), base_columns, "flip {i} still read: it must not change the width");
            assert_eq!(table.cell(0, 0).unwrap().value, base_cell, "flip {i} still read: it must not change the cells");
            mutated_ok += 1;
        }
        flips += 1;
    }
    eprintln!("sweep: {cuts} prefix cuts all refused; {flips} byte flips, {mutated_ok} still read identically, 0 panics");
    assert!(mutated_ok > 0, "the ignored-field flips must still read, proving the sweep reached them");
}

/// Builds a STORED zip with correct CRCs — enough of a real archive to feed
/// the reader hostile *contents* without any fixture file.
fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut table = [0u32; 256];
        for (i, value) in table.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 == 1 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *value = c;
        }
        let mut crc = 0xffff_ffffu32;
        for &byte in data {
            crc = table[((crc ^ u32::from(byte)) & 0xff) as usize] ^ (crc >> 8);
        }
        !crc
    }
    let mut locals = Vec::new();
    let mut centrals = Vec::new();
    let mut offset = 0u32;
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let mut local = Vec::new();
        local.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        local.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(name_bytes);
        local.extend_from_slice(data);
        locals.push(local);
        let mut central = Vec::new();
        central.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0u8; 12]);
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
        centrals.push(central);
        offset += locals.last().map_or(0, |l| l.len()) as u32;
    }
    let mut out: Vec<u8> = locals.concat();
    let central_at = out.len() as u32;
    for central in &centrals {
        out.extend_from_slice(central);
    }
    let central_len = (out.len() - central_at as usize) as u32;
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&central_len.to_le_bytes());
    out.extend_from_slice(&central_at.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}
