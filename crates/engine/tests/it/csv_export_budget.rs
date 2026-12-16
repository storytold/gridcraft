//! CSV and TSV export is capped: two cells far apart in a sheet would otherwise make a file as
//! big as the whole rectangle between them. A refused export is an error and writes nothing.

use gridcraft_engine::Session;
use serde_json::json;

fn two_far_cells() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "a"})).unwrap();
    s.execute("cell.set", json!({"cell": "XFD1048576", "input": "b"})).unwrap();
    s
}

#[test]
fn a_sparse_sheet_spanning_the_grid_is_refused_not_expanded() {
    let mut s = two_far_cells();
    for format in ["csv", "tsv"] {
        let err = s.execute("file.saveBytes", json!({"format": format})).unwrap_err().to_string();
        assert!(err.contains("1048576 rows by 16384 columns") && err.contains("MiB"), "{format}: {err}");
    }
    // Save As and Export write no file, and the document stays as it was.
    let dir = std::env::temp_dir().join(format!("gridcraft-csv-budget-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("big.csv");
    let err = s.execute("file.exportCsv", json!({"path": path.to_str().unwrap()})).unwrap_err().to_string();
    assert!(err.contains("over the limit"), "{err}");
    assert!(!path.exists(), "nothing is written for a refused export");
    std::fs::remove_dir_all(&dir).unwrap();
    // Other formats are unaffected, and so is a small export from the same session.
    assert!(s.execute("file.saveBytes", json!({"format": "xlsx"})).is_ok());
    s.execute("cell.set", json!({"cell": "XFD1048576", "input": ""})).unwrap();
    assert_eq!(s.execute("file.saveBytes", json!({"format": "csv"})).unwrap()["bytes"], 3);
}

#[test]
fn exports_below_the_cap_keep_their_positions() {
    for (corner, bytes) in [("C3", 14), ("Z10", 272), ("XFD8", 131_082)] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "a"})).unwrap();
        s.execute("cell.set", json!({"cell": corner, "input": "b"})).unwrap();
        assert_eq!(s.execute("file.saveBytes", json!({"format": "csv"})).unwrap()["bytes"], bytes, "{corner}");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sylk_comma_decimal_survives_embedded_quote_and_escaped_semicolon() {
        let encode = |bytes: &[u8]| -> String {
            const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::new();
            for chunk in bytes.chunks(3) {
                let n = (chunk[0] as u32) << 16 | ((*chunk.get(1).unwrap_or(&0)) as u32) << 8 | (*chunk.get(2).unwrap_or(&0)) as u32;
                out.push(ALPHABET[(n >> 18) as usize & 63] as char);
                out.push(ALPHABET[(n >> 12) as usize & 63] as char);
                out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
                out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
            }
            out
        };
        let dir = std::env::temp_dir().join(format!("gridcraft-sylk-comma-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.csv");
        let cases: &[(&[u8], &str, &str)] = &[
            (b"ID;P\nC;Y1;X1;Kfoo\"bar\nC;X2;K0,125\nE\n", "0.125", "0,125"),
            (b"ID;P\nC;Y1;X1;K0,125;;tail\nE\n", "0,125;tail", "0.125"),
            (b"ID;P\nC;Y1;X1;Kabc;;K0,125\nE\n", "abc;K0,125", "0.125"),
        ];
        for &(bytes, expected, unexpected) in cases {
            let mut session = gridcraft_engine::Session::new();
            session.execute("file.open", serde_json::json!({"name": "comma.slk", "base64": encode(bytes)})).unwrap();
            let _ = std::fs::remove_file(&path);
            session.execute("file.exportCsv", serde_json::json!({"path": path.to_str().unwrap()})).unwrap();
            let csv = std::fs::read_to_string(&path).unwrap();
            assert!(csv.contains(expected), "expected {expected:?} in {csv:?}");
            assert!(!csv.contains(unexpected), "did not expect {unexpected:?} in {csv:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sylk_bare_cr_does_not_turn_comma_text_into_decimal() {
        let encode = |bytes: &[u8]| -> String {
            const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::new();
            for chunk in bytes.chunks(3) {
                let n = (chunk[0] as u32) << 16 | ((*chunk.get(1).unwrap_or(&0)) as u32) << 8 | (*chunk.get(2).unwrap_or(&0)) as u32;
                out.push(ALPHABET[(n >> 18) as usize & 63] as char);
                out.push(ALPHABET[(n >> 12) as usize & 63] as char);
                out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
                out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
            }
            out
        };
        let dir = std::env::temp_dir().join(format!("gridcraft-sylk-bare-cr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.csv");
        let bytes = b"ID;P\nC;Y1;X1;K0,125\rtail\nE\n";
        let mut session = gridcraft_engine::Session::new();
        session.execute("file.open", serde_json::json!({"name": "bare-cr.slk", "base64": encode(bytes)})).unwrap();
        let _ = std::fs::remove_file(&path);
        session.execute("file.exportCsv", serde_json::json!({"path": path.to_str().unwrap()})).unwrap();
        let csv = std::fs::read_to_string(&path).unwrap();
        assert!(csv.contains("0,125"), "a bare CR is not a record boundary, so the comma text survives: {csv:?}");
        assert!(!csv.contains("0.125"), "the comma inside text must not be rewritten to a dot: {csv:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sylk_nonfinite_comma_decimal_keeps_original_text() {
        let encode = |bytes: &[u8]| -> String {
            const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::new();
            for chunk in bytes.chunks(3) {
                let n = (chunk[0] as u32) << 16 | ((*chunk.get(1).unwrap_or(&0)) as u32) << 8 | (*chunk.get(2).unwrap_or(&0)) as u32;
                out.push(ALPHABET[(n >> 18) as usize & 63] as char);
                out.push(ALPHABET[(n >> 12) as usize & 63] as char);
                out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
                out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
            }
            out
        };
        let dir = std::env::temp_dir().join(format!("gridcraft-sylk-nonfinite-comma-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.csv");
        let bytes = b"ID;P\nC;Y1;X1;K1,0e999\nE\n";
        let mut session = gridcraft_engine::Session::new();
        session.execute("file.open", serde_json::json!({"name": "nonfinite.slk", "base64": encode(bytes)})).unwrap();
        let _ = std::fs::remove_file(&path);
        session.execute("file.exportCsv", serde_json::json!({"path": path.to_str().unwrap()})).unwrap();
        let csv = std::fs::read_to_string(&path).unwrap();
        assert!(csv.contains("1,0e999"), "a non-finite comma decimal keeps its original text: {csv:?}");
        assert!(!csv.contains("1.0e999"), "a non-finite comma decimal must not be rewritten to a dot: {csv:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
