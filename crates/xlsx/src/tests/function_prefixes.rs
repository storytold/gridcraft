//! Original synthetic file formulas must keep their namespace even if the function is newer.
use super::minimal;
use gridcraft_core::{CellRef, Value};
use std::io::Read;

/// Read the literal formula spelling directly from the saved package, without model normalization.
fn formulas(bytes: &[u8]) -> std::collections::BTreeMap<String, String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = Vec::new();
    zip.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_end(&mut xml).unwrap();
    let root = crate::xml::parse(&xml).unwrap();
    root.child("sheetData")
        .unwrap()
        .kids("row")
        .flat_map(|r| r.kids("c"))
        .filter_map(|c| Some((c.attr("r")?.to_string(), c.child("f")?.text.clone())))
        .collect()
}

/// Two full saves and an unrelated edit must retain the supplied spelling, not only its parsed call.
fn roundtrip_formula(text: &str) {
    roundtrip_formula_as(text, text);
}

fn roundtrip_formula_as(text: &str, expected: &str) {
    let xml = format!(r#"<sheetData><row r="1"><c r="A1"><f>{text}</f><v>7</v></c></row></sheetData>"#);
    let mut bytes = minimal(&xml, &[], "", "");
    for _ in 0..2 {
        let (mut wb, _) = crate::read_xlsx(&bytes).unwrap();
        wb.sheet_mut(0).unwrap().set_value(CellRef::parse("Z20").unwrap(), Value::Number(1.0));
        bytes = crate::write_xlsx(&wb).unwrap();
        assert_eq!(formulas(&bytes)["A1"], expected);
    }
}

/// Existing M365 functions are preserved without needing to implement their calculation.
#[test]
fn future_prefixes_known_m365_survive_read_and_save() {
    for formula in [r#"_xlfn.STOCKHISTORY("SYNTHETIC",1)"#, r#"_xlfn.TRANSLATE("test","ro","en")"#, r#"_xlfn.DETECTLANGUAGE("test")"#] {
        roundtrip_formula(formula);
    }
}

/// Unknown functions, nested calls and the worksheet namespace must remain distinguishable.
#[test]
fn future_prefixes_unknown_survive_read_and_save() {
    for formula in [
        r#"_xlfn.COPILOT("SYNTHETIC")"#,
        "_xlfn.SYNTHETICFUTURE(B1)",
        "SUM(_xlfn.SYNTHETICFUTURE(B1),1)",
        "_xlfn._xlws.SYNTHETICFILTER(B1)",
        "_xludf.SUM(1)",
    ] {
        roundtrip_formula(formula);
    }
}

/// Shared descendants get both shifted references and the master's unknown-function namespace.
#[test]
fn future_prefixes_shared_and_array_formulas_survive() {
    let xml = r#"<sheetData><row r="1"><c r="A1"><f t="shared" si="0" ref="A1:A2">_xlfn.SYNTHETICFUTURE(B1)</f><v>7</v></c></row><row r="2"><c r="A2"><f t="shared" si="0"/><v>8</v></c></row><row r="3"><c r="A3"><f t="array" ref="A3">_xlfn.SYNTHETICARRAY(B1)</f><v>9</v></c></row></sheetData>"#;
    let (wb, _) = crate::read_xlsx(&minimal(xml, &[], "", "")).unwrap();
    let bytes = crate::write_xlsx(&wb).unwrap();
    let f = formulas(&bytes);
    assert_eq!(f["A1"], "_xlfn.SYNTHETICFUTURE(B1)");
    assert_eq!(f["A2"], "_xlfn.SYNTHETICFUTURE(B2)");
    assert_eq!(f["A3"], "_xlfn.SYNTHETICARRAY(B1)");
}

/// Namespace metadata belongs to each occurrence: a bare call must not inherit another call's tag.
#[test]
fn mixed_namespaces_on_the_same_function_remain_distinct() {
    for formula in ["_xlfn.SYNTHETICFUTURE(A1)+SYNTHETICFUTURE(B1)", "_xlfn.SYNTHETICFUTURE(_xlfn._xlws.SYNTHETICFUTURE(A1))+SYNTHETICFUTURE(B1)"] {
        roundtrip_formula(formula);
    }
}

/// Canonical known functions still need occurrence metadata when bare and prefixed calls mix.
#[test]
fn mixed_namespaces_on_known_functions_remain_distinct() {
    for formula in [
        "XLOOKUP(B1,C1:C3,D1:D3)+_xlfn.XLOOKUP(B2,C1:C3,D1:D3)",
        "_xlfn.XLOOKUP(B1,C1:C3,D1:D3)+XLOOKUP(B2,C1:C3,D1:D3)+_xlfn.XLOOKUP(B3,C1:C3,D1:D3)",
        "FILTER(B1:B3,B1:B3>0)+_xlfn._xlws.FILTER(C1:C3,C1:C3>0)",
        "_xlfn._xlws.FILTER(B1:B3,B1:B3>0)+FILTER(C1:C3,C1:C3>0)",
    ] {
        roundtrip_formula(formula);
    }
}

/// Operator-generated TRIMRANGE calls do not consume imported call occurrence metadata.
#[test]
fn generated_trim_calls_do_not_steal_imported_namespaces() {
    for (source, expected) in [
        (
            "_xlfn._TRO_ALL(A1:B2)+TRIMRANGE(C1:D2,1,1)+_xlfn.TRIMRANGE(E1:F2,1,1)",
            "_xlfn.TRIMRANGE(A1:B2,3,3)+TRIMRANGE(C1:D2,1,1)+_xlfn.TRIMRANGE(E1:F2,1,1)",
        ),
        (
            "TRIMRANGE(C1:D2,1,1)+_xlfn._TRO_ALL(A1:B2)+_xlfn.TRIMRANGE(E1:F2,1,1)",
            "TRIMRANGE(C1:D2,1,1)+_xlfn.TRIMRANGE(A1:B2,3,3)+_xlfn.TRIMRANGE(E1:F2,1,1)",
        ),
        ("TRIMRANGE(_xlfn._TRO_ALL(A1:B2),1,1)+_xlfn.TRIMRANGE(C1:D2,1,1)", "TRIMRANGE(_xlfn.TRIMRANGE(A1:B2,3,3),1,1)+_xlfn.TRIMRANGE(C1:D2,1,1)"),
        ("_xlfn._TRO_ALL(TRIMRANGE(A1:B2,1,1))+_xlfn.TRIMRANGE(C1:D2,1,1)", "_xlfn.TRIMRANGE(TRIMRANGE(A1:B2,1,1),3,3)+_xlfn.TRIMRANGE(C1:D2,1,1)"),
        ("A1.:.B2+TRIMRANGE(C1:D2,1,1)+_xlfn.TRIMRANGE(E1:F2,1,1)", "_xlfn.TRIMRANGE(A1:B2,3,3)+TRIMRANGE(C1:D2,1,1)+_xlfn.TRIMRANGE(E1:F2,1,1)"),
    ] {
        let xml = format!(r#"<sheetData><row r="1"><c r="A1"><f>{source}</f><v>7</v></c></row></sheetData>"#);
        let mut bytes = minimal(&xml, &[], "", "");
        for _ in 0..2 {
            let (wb, _) = crate::read_xlsx(&bytes).unwrap();
            bytes = crate::write_xlsx(&wb).unwrap();
            assert_eq!(formulas(&bytes)["A1"], expected, "source: {source}");
        }
    }
}

/// OOXML length bounds are characters; multibyte literals must not discard namespaces.
#[test]
fn unicode_literals_within_character_limit_keep_future_namespaces() {
    let text = "ț".repeat(gridcraft_formula::MAX_FORMULA_LEN / 2);
    let formula = format!("_xlfn.SYNTHETICUNICODE(\"{text}\")");
    assert!(formula.len() > gridcraft_formula::MAX_FORMULA_LEN);
    assert!(formula.chars().count() < gridcraft_formula::MAX_FORMULA_LEN);
    // XLSX writes a long scalar string as a concatenation of literals of at most 255 UTF-16 units.
    let length = text.chars().count();
    let chunks: Vec<_> = (0..length).step_by(255).map(|start| format!(r#""{}""#, "ț".repeat((length - start).min(255)))).collect();
    let expected = format!("_xlfn.SYNTHETICUNICODE(({}))", chunks.join("&"));
    roundtrip_formula_as(&formula, &expected);
}

/// Legacy implicit-intersection analysis must retain namespaces while adding and removing `@`.
#[test]
fn legacy_intersection_roundtrip_keeps_imported_call_namespaces() {
    let functions = crate::FunctionInfo { is_builtin: |_| false, is_scalar_arg: |_, _| true };
    for source in ["_xlfn.SYNTHETICFUTURE(B1)", "SYNTHETICFUTURE(B1)+_xlfn.SYNTHETICFUTURE(C1)"] {
        let xml = format!(r#"<sheetData><row r="1"><c r="A1"><f>{source}</f><v>7</v></c></row></sheetData>"#);
        let mut bytes = minimal(&xml, &[], "", "");
        for _ in 0..2 {
            let (wb, _) = crate::read_xlsx_with(&bytes, functions).unwrap();
            let formula = wb.sheet(0).unwrap().cell(CellRef::new(0, 0)).unwrap().formula.as_ref().unwrap();
            assert!(formula.text.contains('@'), "legacy analysis must run: {}", formula.text);
            assert!(!formula.file_functions.is_empty(), "read must retain imported namespaces");
            bytes = crate::write_xlsx_with(&wb, crate::XlsxKind::Workbook, functions).unwrap();
            assert_eq!(formulas(&bytes)["A1"], source);
        }
    }
}
