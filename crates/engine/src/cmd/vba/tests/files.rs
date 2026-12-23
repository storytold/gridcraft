use super::*;
fn prepared() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("matching interpreter").into());
    s
}
fn cell(s: &Session, at: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(at).unwrap())
}
#[test]
fn file_authorization_is_explicit_and_not_replayable() {
    let mut s = session();
    assert!(s.execute("vba.files", json!({})).is_err());
    assert!(s.execute("vba.files", json!({"path":"unused","writable":"yes"})).is_err());
    assert_eq!(s.execute("vba.filesStatus", json!({})).unwrap()["configured"], false);
    assert!(crate::record::NOT_RECORDED.contains(&"vba.files"));
    assert!(matches!(crate::macros::policy::macro_policy("vba.files", &json!({"path":"x"}), Trust::Local), crate::macros::policy::Policy::Deny(_)));
}
fn live_binary_udt_writes_disk_cells_and_reads_across_process_requests() {
    let path = std::env::temp_dir().join(format!("gridcraft-live-binary-{}.bin", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut s = prepared();
    s.execute("vba.files", json!({"path":path,"writable":true,"create":true})).unwrap();
    let source = include_str!("../../../../../../examples/vba/BinaryDemo.bas")
        .replace("GRIDCRAFT_BINARY_DEMO_PATH", &path.to_string_lossy().replace('"', "\"\""));
    s.execute("vba.saveModule", json!({"name":"BinaryDemo","source":source})).unwrap();
    for name in ["GravarELer", "LerNovamente", "TestarRandom"] {
        s.execute("vba.run", json!({"name":format!("BinaryDemo.{name}")})).unwrap();
    }
    for (at, v) in [
        ("A1", Value::Number(42.)),
        ("B1", Value::text("café")),
        ("C1", Value::Number(8.)),
        ("D1", Value::Number(9.)),
        ("A2", Value::Number(42.)),
        ("B2", Value::text("café")),
    ] {
        assert_eq!(cell(&s, at), v, "{at}");
    }
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..8], &[42, 0, 0, 0, b'c', b'a', b'f', 0xe9]);
    assert_eq!(bytes.len(), 24);
    assert_eq!(cell(&s, "A3"), Value::Number(57.));
    assert_eq!(cell(&s, "B3"), Value::Number(24.));
    assert_eq!(cell(&s, "C3"), Value::Number(4.));
    s.execute("vba.files", json!({"path":null})).unwrap();
    assert!(s.execute("vba.run", json!({"name":"BinaryDemo.LerNovamente"})).is_err());
    let _ = std::fs::remove_file(path);
}
fn live_exposed_records_box_and_restore_without_becoming_shared_values() {
    let mut s = prepared();
    for (name, kind, source) in [
        ("PublicRecords", "class", include_str!("../../../../../../examples/vba/interop/PublicRecords.cls")),
        ("VariantDemo", "standard", include_str!("../../../../../../examples/vba/interop/VariantDemo.bas")),
    ] {
        s.execute("vba.saveModule", json!({"name":name,"kind":kind,"source":source})).unwrap();
    }
    for name in ["CopiarType", "LerCopia"] {
        s.execute("vba.run", json!({"name":format!("VariantDemo.{name}")})).unwrap();
    }
    for (at, v) in
        [("A1", Value::Number(7.)), ("B1", Value::Number(36.)), ("C1", Value::text("Item")), ("A2", Value::Number(7.)), ("B2", Value::text("ABC "))]
    {
        assert_eq!(cell(&s, at), v, "{at}");
    }
}

fn live_v43_text_files_write_input_width_and_locks() {
    let path = std::env::temp_dir().join(format!("gridcraft-live-text43-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut s = prepared();
    s.execute("vba.files", json!({"path":path,"writable":true,"create":true})).unwrap();
    let source = include_str!("../../../../../../examples/vba/text_v43/TextFilesDemo.bas")
        .replace("GRIDCRAFT_TEXT_DEMO_PATH", &path.to_string_lossy().replace('"', "\"\""));
    s.execute("vba.saveModule", json!({"name":"Text43","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"Text43.Main"})).unwrap();
    let mut expected = b"\"Hello World\",234\r\n\r\n\"campo\",42,\"dois\"\r\n".to_vec();
    expected.extend_from_slice(b"#TRUE#,#NULL#,#ERROR 2001#,\"\",3.5\r\n");
    expected.extend_from_slice(b"#1900-01-01 06:00:00#\r\n");
    assert_eq!(std::fs::read(&path).unwrap(), expected);
    for (at, v) in [
        ("A1", Value::text("Hello World")),
        ("A2", Value::Number(234.)),
        ("A3", Value::Number(0.)),
        ("A4", Value::text("campo")),
        ("A5", Value::Number(42.)),
        ("A6", Value::text("dois")),
        ("A7", Value::Number(0.)),
        ("A8", Value::Bool(true)),
        ("A9", Value::text("Null")),
        ("A10", Value::text("Error")),
        ("A11", Value::Number(0.)),
        ("A12", Value::text("String")),
        ("A13", Value::Number(4.)),
        ("A14", Value::Bool(true)),
        ("A15", Value::Number(62.)),
    ] {
        assert_eq!(cell(&s, at), v, "{at}");
    }
    s.execute("vba.run", json!({"name":"Text43.Wrap"})).unwrap();
    assert_eq!(cell(&s, "B1"), Value::text("[01234][56789]"));
    assert_eq!(std::fs::read(&path).unwrap(), b"01234\r\n56789\r\n");
    s.execute("vba.run", json!({"name":"Text43.Locks"})).unwrap();
    for (at, v) in [("C1", Value::Number(1.)), ("C2", Value::Number(70.)), ("C3", Value::Number(0.)), ("C4", Value::Number(0.))] {
        assert_eq!(cell(&s, at), v, "{at}");
    }
    s.execute("vba.files", json!({"path":null})).unwrap();
    std::fs::remove_file(path).unwrap();
}

fn live_v44_input_eof_preserves_variables_cursor_and_width_newlines() {
    let path = std::env::temp_dir().join(format!("gridcraft-live-text44-{}.txt", std::process::id()));
    let mut s = prepared();
    for (data, variable, initial) in [(b"123".as_slice(), "n", "99"), (b"abc", "text", "\"kept\"")] {
        std::fs::write(&path, data).unwrap();
        s.execute("vba.files", json!({"path":path,"writable":true})).unwrap();
        let source = format!(
            r#"Option Explicit
Sub Main()
 Dim n As Long, text As String
 {variable} = {initial}
 Open "{}" For Input Shared As #1
 On Error Resume Next
 Input #1, {variable}
 Range("A1").Value = Err.Number
 On Error GoTo 0
 Range("A2").Value = {variable}
 Range("A3").Value = Seek(1)
 Close #1
 Open "{}" For Output Shared As #1
 Width #1, 5
 Print #1, "ab" & vbCrLf & "cd";
 Print #1, vbLf & "efghi";
 Print #1, "j";
 Close #1
End Sub"#,
            path.to_string_lossy(),
            path.to_string_lossy()
        );
        s.execute("vba.saveModule", json!({"name":"Text44","source":source})).unwrap();
        s.execute("vba.run", json!({"name":"Text44.Main"})).unwrap();
        assert_eq!(cell(&s, "A1"), Value::Number(62.));
        assert_eq!(cell(&s, "A2"), if variable == "n" { Value::Number(99.) } else { Value::text("kept") });
        assert_eq!(cell(&s, "A3"), Value::Number(1.));
        assert_eq!(std::fs::read(&path).unwrap(), b"ab\r\ncd\nefghi\r\nj");
        s.execute("vba.files", json!({"path":null})).unwrap();
    }
    std::fs::remove_file(path).unwrap();
}
fn live_v39_strconv_sequential_text_real_bytes_and_checkpoint() {
    let path = std::env::temp_dir().join(format!("gridcraft-live-text39-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut s = prepared();
    s.execute("vba.files", json!({"path":path,"writable":true,"create":true})).unwrap();
    let source = include_str!("../../../../../../examples/vba/text_v39/TextDemo.bas")
        .replace("GRIDCRAFT_TEXT_DEMO_PATH", &path.to_string_lossy().replace('"', "\"\""));
    s.execute("vba.saveModule", json!({"name":"Text39","source":source})).unwrap();
    for name in ["Main", "Again"] {
        s.execute("vba.run", json!({"name":format!("Text39.{name}")})).unwrap();
    }
    let second = format!("A   B{} 42 NullError 2001", " ".repeat(9));
    for (at, v) in [
        ("A1", Value::text("café")),
        ("A2", Value::Number(4.)),
        ("B1", Value::text("Olá Mundo")),
        ("B2", Value::text(second.as_str())),
        ("B3", Value::Number(0.)),
        ("B4", Value::text("  fim+append")),
        ("B5", Value::Bool(true)),
        ("C1", Value::Number(62.)),
        ("C2", Value::text("kept")),
        ("C3", Value::Number(54.)),
        ("D1", Value::text("café")),
        ("D2", Value::Number(4.)),
    ] {
        assert_eq!(cell(&s, at), v, "{at}");
    }
    let mut expected = b"Ol\xe1 Mundo\r\n".to_vec();
    expected.extend_from_slice(second.as_bytes());
    expected.extend_from_slice(b"\r\n\r\n  fim+append\r\n");
    assert_eq!(std::fs::read(&path).unwrap(), expected);
    s.execute("vba.files", json!({"path":null})).unwrap();
    std::fs::remove_file(path).unwrap();
}

fn live_v48_range_locks_enforce_exact_reads_and_persist_until_close_or_reset() {
    let path = std::env::temp_dir().join(format!("gridcraft-live-ranges48-{}.bin", std::process::id()));
    std::fs::write(&path, b"0123456789abcdef").unwrap();
    let mut s = prepared();
    s.execute("vba.files", json!({"path":path,"writable":true})).unwrap();
    let source = include_str!("../../../../../../examples/vba/file_locks_v48/RangeLocksDemo.bas")
        .replace("GRIDCRAFT_LOCK_DEMO_PATH", &path.to_string_lossy().replace('"', "\"\""));
    s.execute("vba.saveModule", json!({"name":"Locks48","source":source})).unwrap();
    s.execute("vba.run", json!({"name":"Locks48.Main"})).unwrap();
    for (at, expected) in [
        ("A1", 48.),
        ("A2", 70.),
        ("B2", 123456.),
        ("C2", 2.),
        ("A3", 70.),
        ("A4", 0.),
        ("A5", 70.),
        ("A6", 88.),
        ("A7", 70.),
        ("B7", 70.),
        ("A8", 0.),
        ("D1", 70.),
        ("D2", 70.),
        ("D3", 0.),
        ("D4", 0.),
        ("E1", 70.),
        ("E2", 0.),
    ] {
        assert_eq!(cell(&s, at), Value::Number(expected), "{at}");
    }
    s.execute("vba.run", json!({"name":"Locks48.Hold"})).unwrap();
    assert_eq!(s.execute("vba.filesStatus", json!({})).unwrap()["openFiles"], 1);
    s.execute("vba.run", json!({"name":"Locks48.ProbeAndClose"})).unwrap();
    assert_eq!(cell(&s, "F1"), Value::Number(70.));
    assert_eq!(cell(&s, "F2"), Value::Number(0.));
    s.execute("vba.run", json!({"name":"Locks48.Hold"})).unwrap();
    s.execute("vba.reset", json!({})).unwrap();
    assert_eq!(s.execute("vba.filesStatus", json!({})).unwrap()["openFiles"], 0);
    s.execute("vba.run", json!({"name":"Locks48.Hold"})).unwrap();
    s.execute("vba.files", json!({"path":null})).unwrap();
    std::fs::remove_file(path).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_binary_udt_writes_disk_cells_and_reads_across_process_requests => [],
        live_exposed_records_box_and_restore_without_becoming_shared_values => [],
        live_v43_text_files_write_input_width_and_locks => [],
        live_v44_input_eof_preserves_variables_cursor_and_width_newlines => [],
        live_v39_strconv_sequential_text_real_bytes_and_checkpoint => [],
        live_v48_range_locks_enforce_exact_reads_and_persist_until_close_or_reset => [],
    );
}
