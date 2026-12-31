use super::*;

#[test]
fn imported_indirect_convention_applies_after_xlsx_reopen() {
    use gridcraft_core::Value;
    use gridcraft_model::IndirectReferenceSyntax;
    use serde_json::json;

    let mut book = Workbook::new();
    book.calc.indirect_reference_syntax = Some(IndirectReferenceSyntax::ExcelR1C1);
    let a1 = CellRef::parse("A1").unwrap();
    let b1 = CellRef::parse("B1").unwrap();
    book.sheet_mut(0).unwrap().set_value(a1, Value::Number(41.0));
    let bytes = gridcraft_xlsx::write_xlsx(&book).unwrap();

    let mut session = crate::Session::new();
    session.execute("file.open", json!({"name": "refs.xlsx", "base64": base64_encode(&bytes)})).unwrap();
    session.execute("cell.set", json!({"cell": "B1", "input": r#"=INDIRECT("R1C1")"#})).unwrap();
    assert_eq!(session.doc().unwrap().wb.sheet(0).unwrap().value(b1), Value::Number(41.0));
    let saved = session.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();

    let mut reopened = crate::Session::new();
    reopened.execute("file.open", json!({"name": "refs.xlsx", "base64": saved["base64"]})).unwrap();
    reopened.execute("cell.set", json!({"cell": "A1", "input": "73"})).unwrap();
    let book = &reopened.doc().unwrap().wb;
    assert!(!book.calc.r1c1);
    assert_eq!(book.calc.indirect_reference_syntax, Some(IndirectReferenceSyntax::ExcelR1C1));
    assert_eq!(book.sheet(0).unwrap().value(b1), Value::Number(73.0));
}

#[test]
fn bare_aggregate_rank_recalculates_after_xlsx_reopen() {
    use gridcraft_core::{CellError, Value};
    use gridcraft_model::{Cell, Formula};
    use serde_json::json;

    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    for (at, n) in [("A1", 10.0), ("A2", 20.0), ("A3", 30.0), ("A4", 40.0), ("B1", 1.0), ("B2", 2.0)] {
        sh.set_value(CellRef::parse(at).unwrap(), Value::Number(n));
    }
    let text = "AGGREGATE(14,6,A1:A4,B1:B2)";
    for (column, dynamic) in [(3, false), (5, true)] {
        for row in 0..3 {
            let mut formula = Formula::new(text);
            formula.dynamic = dynamic;
            sh.cells.set(CellRef::new(row, column), Cell::formula(formula));
        }
    }

    let expected = [Value::Number(40.0), Value::Number(30.0), Value::Error(CellError::Value)];
    let assert_values = |session: &crate::Session, middle: f64| {
        let sh = session.doc().unwrap().wb.sheet(0).unwrap();
        for (column, dynamic) in [(3, false), (5, true)] {
            for (row, original) in expected.iter().enumerate() {
                let at = CellRef::new(row as u32, column);
                let cell = sh.cell(at).unwrap();
                let formula = cell.formula.as_ref().unwrap();
                assert_eq!(formula.text, text);
                assert_eq!(formula.dynamic, dynamic);
                let value = if row == 1 { Value::Number(middle) } else { original.clone() };
                assert_eq!(sh.value(at), value, "row {row}, dynamic {dynamic}");
            }
        }
    };

    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();
    let mut session = crate::Session::new();
    session.execute("file.open", json!({"name": "ranks.xlsx", "base64": base64_encode(&bytes)})).unwrap();
    assert_values(&session, 30.0);
    let saved = session.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    let mut reopened = crate::Session::new();
    reopened.execute("file.open", json!({"name": "ranks.xlsx", "base64": saved["base64"]})).unwrap();
    assert_values(&reopened, 30.0);
    reopened.execute("cell.set", json!({"cell": "B2", "input": "3"})).unwrap();
    assert_values(&reopened, 20.0);
}

fn book(rtl: bool, cells: &[(&str, gridcraft_core::Value, gridcraft_model::HAlign)]) -> Workbook {
    let mut wb = Workbook::new();
    let ids: Vec<_> = cells.iter().map(|(_, _, h)| wb.styles.derive(gridcraft_model::StyleId::DEFAULT, |st| st.align.h = *h)).collect();
    let sh = wb.sheet_mut(0).unwrap();
    sh.right_to_left = rtl;
    for ((at, value, _), id) in cells.iter().zip(ids) {
        let c = CellRef::parse(at).unwrap();
        sh.set_value(c, value.clone());
        sh.set_style(c, id);
    }
    wb
}

fn copied(wb: &Workbook, range: &str) -> String {
    let r = RangeRef::parse(range).unwrap();
    range_html(wb, 0, r, &crate::display::range_text(wb, 0, r)).unwrap()
}

/// A stale legacy symlink and its target remain untouched when a workbook is saved.
#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn save_preserves_a_preexisting_legacy_temp_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let victim = dir.path().join("victim.txt");
    std::fs::write(&victim, b"original").unwrap();
    let dest = dir.path().join("book.xlsx");
    let temp = dir.path().join("book.xlsx.sctmp");
    std::os::unix::fs::symlink(&victim, &temp).unwrap();
    write_file(dest.to_str().unwrap(), b"new").unwrap();
    assert_eq!(std::fs::read(&victim).unwrap(), b"original");
    assert!(std::fs::symlink_metadata(&temp).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read(&dest).unwrap(), b"new");
}

/// Repeated saves leave a pre-existing legacy temporary file untouched.
#[cfg(not(target_arch = "wasm32"))]
#[cfg(unix)]
#[test]
fn save_preserves_a_preexisting_legacy_temp_file_and_can_save_again() {
    let dir = tempfile::tempdir().unwrap();
    let temp = dir.path().join("book.xlsx.sctmp");
    std::fs::write(&temp, b"original").unwrap();
    let dest = dir.path().join("book.xlsx");
    write_file(dest.to_str().unwrap(), b"new").unwrap();
    assert_eq!(std::fs::read(&temp).unwrap(), b"original");
    assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    write_file(dest.to_str().unwrap(), b"newer").unwrap();
    assert_eq!(std::fs::read(&temp).unwrap(), b"original");
    assert_eq!(std::fs::read(&dest).unwrap(), b"newer");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "successful saves leave no new temp files");
}

#[test]
fn native_save_warns_about_an_unsupported_imported_chart_and_keeps_the_rest() {
    use gridcraft_core::Value;
    use gridcraft_model::preserved::{Preserved, PreservedPart, PreservedRel, PreservedSheet};
    use serde_json::json;
    use std::io::{Cursor, Read, Write};
    use std::sync::Arc;

    let mut source = Workbook::new();
    let cell = CellRef::new(0, 0);
    source.sheet_mut(0).unwrap().set_value(cell, Value::Number(23.0));
    let mut charts = Preserved::default();
    for (i, name) in ["Omitted", "Kept"].into_iter().enumerate() {
        let id = format!("chart{}", i + 1);
        let target = format!("xl/chartsheets/sheet{}.xml", i + 1);
        charts.sheets.push(PreservedSheet { name: name.into(), before: 1, rel_id: id.clone(), sheet_id: i as u32 + 2, ..Default::default() });
        charts.rels.push(PreservedRel {
            id,
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet".into(),
            target: target.clone(),
            external: false,
        });
        charts.parts.push(PreservedPart {
            name: target,
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml".into(),
            data: Arc::from(&br#"<chartsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView workbookViewId="0"/></sheetViews></chartsheet>"#[..]),
            ..Default::default()
        });
    }
    source.preserved = Some(Arc::new(charts));
    let xlsx = gridcraft_xlsx::write_xlsx(&source).unwrap();
    // An XLSX reader can retain a chart sheet with this legacy tab name, but the
    // stricter native model cannot write it again. The independent sibling is valid.
    let unsupported_name = "A chart-sheet name longer than 31 characters";
    let mut original = zip::ZipArchive::new(Cursor::new(xlsx)).unwrap();
    let mut rebuilt = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..original.len() {
        let mut part = original.by_index(i).unwrap();
        let name = part.name().unwrap().into_owned();
        rebuilt.start_file(name.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
        if name == "xl/workbook.xml" {
            let mut xml = String::new();
            part.read_to_string(&mut xml).unwrap();
            assert!(xml.contains("name=\"Omitted\""));
            rebuilt.write_all(xml.replace("name=\"Omitted\"", &format!("name=\"{unsupported_name}\"")).as_bytes()).unwrap();
        } else {
            std::io::copy(&mut part, &mut rebuilt).unwrap();
        }
    }
    let imported = rebuilt.finish().unwrap().into_inner();
    let mut session = crate::Session::new();
    session.execute("file.open", json!({"name": "mixed.xlsx", "base64": super::base64_encode(&imported)})).unwrap();

    let doc = session.doc().unwrap();
    let chart_names = |wb: &Workbook| wb.preserved.as_ref().unwrap().sheets.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    assert_eq!(chart_names(&doc.wb), [unsupported_name, "Kept"]);
    for format in ["json", "scjson"] {
        let saved = session.execute("file.saveBytes", json!({"format": format})).unwrap();
        let warnings = saved["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].as_str().unwrap().contains(unsupported_name));
        assert!(!warnings[0].as_str().unwrap().contains("Kept"));

        let mut reopened = crate::Session::new();
        reopened.execute("file.open", json!({"name": format!("mixed.{format}"), "base64": saved["base64"]})).unwrap();
        let wb = &reopened.doc().unwrap().wb;
        assert_eq!(wb.sheet(0).unwrap().value(cell), Value::Number(23.0));
        assert_eq!(chart_names(wb), ["Kept"]);
    }
    assert_eq!(chart_names(&session.doc().unwrap().wb), [unsupported_name, "Kept"]);
}

#[test]
fn native_save_omits_unsupported_external_chart_graph_with_warning_and_keeps_sibling() {
    use gridcraft_model::preserved::{Preserved, PreservedPart, PreservedRel, PreservedSheet};
    use serde_json::json;
    use std::sync::Arc;

    let mut source = Workbook::new();
    let mut charts = Preserved::default();
    for (i, name) in ["Omitted", "Kept"].into_iter().enumerate() {
        let id = format!("chart{}", i + 1);
        let target = format!("xl/chartsheets/sheet{}.xml", i + 1);
        charts.sheets.push(PreservedSheet { name: name.into(), before: 1, rel_id: id.clone(), sheet_id: i as u32 + 2, ..Default::default() });
        charts.rels.push(PreservedRel {
            id,
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet".into(),
            target: target.clone(),
            external: false,
        });
        let mut part = PreservedPart {
            name: target,
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml".into(),
            data: Arc::from(&br#"<chartsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#[..]),
            ..Default::default()
        };
        if i == 0 {
            // The opaque owner XML references this unsupported external relationship. Dropping
            // only the relationship would leave a dangling r:id, so native save omits this graph.
            part.data = Arc::from(
                &br#"<chartsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><extLst><ext uri="urn:example:inert"><future r:id="unsupportedExternal"/></ext></extLst></chartsheet>"#[..],
            );
            part.rels.push(PreservedRel {
                id: "unsupportedExternal".into(),
                rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalData".into(),
                target: "https://example.invalid/opaque".into(),
                external: true,
            });
        }
        charts.parts.push(part);
    }
    source.preserved = Some(Arc::new(charts));
    let xlsx = gridcraft_xlsx::write_xlsx(&source).unwrap();
    for format in ["json", "scjson"] {
        let mut session = crate::Session::new();
        session.execute("file.open", json!({"name": "mixed.xlsx", "base64": super::base64_encode(&xlsx)})).unwrap();
        let original_names: Vec<_> = session.doc().unwrap().wb.preserved.as_ref().unwrap().sheets.iter().map(|sheet| sheet.name.as_str()).collect();
        assert_eq!(original_names, ["Omitted", "Kept"]);

        let saved = session.execute("file.saveBytes", json!({"format": format})).unwrap();
        let warnings = saved["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].as_str().unwrap().contains("unsupported external relationships"));
        assert!(warnings[0].as_str().unwrap().contains("Omitted"));
        assert!(warnings[0].as_str().unwrap().contains("Other valid chart sheets"));

        let mut reopened = crate::Session::new();
        reopened.execute("file.open", json!({"name": format!("mixed.{format}"), "base64": saved["base64"]})).unwrap();
        let names: Vec<_> = reopened.doc().unwrap().wb.preserved.as_ref().unwrap().sheets.iter().map(|sheet| sheet.name.as_str()).collect();
        assert_eq!(names, ["Kept"]);
        assert_eq!(
            session.doc().unwrap().wb.preserved.as_ref().unwrap().sheets.iter().map(|sheet| sheet.name.as_str()).collect::<Vec<_>>(),
            ["Omitted", "Kept"],
            "the source workbook remains intact after the native copy"
        );
    }
}

#[test]
fn native_save_omits_chart_sheets_that_plot_a_linked_workbook_or_a_missing_sheet() {
    use gridcraft_model::preserved::{Preserved, PreservedPart, PreservedRel, PreservedSheet};
    use serde_json::json;
    use std::sync::Arc;

    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let rel = |id: &str, kind: &str, target: &str| PreservedRel {
        id: id.into(),
        rel_type: format!("{office}/{kind}"),
        target: target.into(),
        external: false,
    };
    let part = |name: &str, content_type: &str, data: String, rels: Vec<PreservedRel>| PreservedPart {
        name: name.into(),
        content_type: format!("application/vnd.openxmlformats-officedocument.{content_type}"),
        data: Arc::from(data.as_bytes()),
        rels,
        ..Default::default()
    };
    let mut source = Workbook::new();
    let mut charts = Preserved::default();
    for (i, (name, formula)) in [("Linked", "[1]Sheet1!$A$1"), ("Stale", "Sheet1!$B$1"), ("Kept", "[0]!Series")].into_iter().enumerate() {
        let n = i + 1;
        let (sheet, drawing, chart) =
            (format!("xl/chartsheets/sheet{n}.xml"), format!("xl/drawings/drawing{n}.xml"), format!("xl/charts/chart{n}.xml"));
        let id = format!("chart{n}");
        charts.sheets.push(PreservedSheet { name: name.into(), before: 1, rel_id: id.clone(), sheet_id: n as u32 + 1, ..Default::default() });
        charts.rels.push(rel(&id, "chartsheet", &sheet));
        charts.parts.push(part(
            &sheet,
            "spreadsheetml.chartsheet+xml",
            format!(r#"<chartsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{office}"><drawing r:id="rId1"/></chartsheet>"#),
            vec![rel("rId1", "drawing", &drawing)],
        ));
        charts.parts.push(part(
            &drawing,
            "drawing+xml",
            r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"/>"#.into(),
            vec![rel("rId1", "chart", &chart)],
        ));
        charts.parts.push(part(
            &chart,
            "drawingml.chart+xml",
            format!(r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:f>{formula}</c:f></c:chartSpace>"#),
            vec![],
        ));
    }
    source.preserved = Some(Arc::new(charts));
    let xlsx = gridcraft_xlsx::write_xlsx(&source).unwrap();
    let chart_names = |wb: &Workbook| wb.preserved.as_ref().unwrap().sheets.iter().map(|s| s.name.clone()).collect::<Vec<_>>();

    let mut session = crate::Session::new();
    session.execute("file.open", json!({"name": "linked.xlsx", "base64": super::base64_encode(&xlsx)})).unwrap();
    assert_eq!(chart_names(&session.doc().unwrap().wb), ["Linked", "Stale", "Kept"]);
    for format in ["json", "scjson"] {
        let saved = session.execute("file.saveBytes", json!({"format": format})).unwrap();
        let warnings = saved["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].as_str().unwrap().contains("Linked"));
        assert!(!warnings[0].as_str().unwrap().contains("Stale"));
        let mut reopened = crate::Session::new();
        reopened.execute("file.open", json!({"name": format!("linked.{format}"), "base64": saved["base64"]})).unwrap();
        assert_eq!(chart_names(&reopened.doc().unwrap().wb), ["Stale", "Kept"]);
    }

    // Once the sheet a chart plots is gone, the chart and its cached values leave the file too.
    let (mut wb, _) = open_bytes("linked.xlsx", &xlsx).unwrap();
    wb.sheet_mut(0).unwrap().name = "Replaced".into();
    let (back, _) = open_bytes("linked.json", &save_bytes(&wb, "linked.json").unwrap()).unwrap();
    assert_eq!(chart_names(&back), ["Kept"]);
    assert_eq!(back.preserved.as_ref().unwrap().parts.len(), 3, "only the kept chart's graph is in the file");
}

#[test]
fn damaged_chart_sheets_leave_the_rest_of_a_native_workbook_openable() {
    let mut wb = Workbook::new();
    let cell = CellRef::new(0, 0);
    wb.sheet_mut(0).unwrap().set_value(cell, gridcraft_core::Value::Number(23.0));
    let mut file = serde_json::to_value(&wb).unwrap();
    file["chart_sheets"] = serde_json::json!({"sheets": "not a list"});
    let (back, warnings) = open_bytes("damaged.json", file.to_string().as_bytes()).unwrap();
    assert_eq!(back.sheet(0).unwrap().value(cell), gridcraft_core::Value::Number(23.0));
    assert!(back.preserved.is_none());
    assert!(warnings.iter().any(|w| w.contains("chart sheets")), "{warnings:?}");
}

/// Isolate each native save fixture and clean it on normal return or unwinding. Set
/// `GRIDCRAFT_RETAIN_TEST_FIXTURES` to retain diagnostics on workstations that forbid cleanup.
#[cfg(not(target_arch = "wasm32"))]
fn save_fixture(label: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("gridcraft-save-{label}-"))
        .disable_cleanup(std::env::var_os("GRIDCRAFT_RETAIN_TEST_FIXTURES").is_some())
        .tempdir()
        .unwrap()
}

/// New saves inherit the process umask just like an ordinary newly created file.
#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn new_workbook_save_keeps_default_creation_permissions() {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let fixture = save_fixture("new-permissions");
    let reference = fixture.path().join("ordinary.txt");
    // The save asks for 0644; the reference asks for the same, so both meet the same umask.
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&reference).unwrap();
    let saved = fixture.path().join("synthetic.xlsx");
    write_file(saved.to_str().unwrap(), b"synthetic workbook bytes").unwrap();
    let expected = std::fs::metadata(&reference).unwrap().permissions().mode() & 0o777;
    let actual = std::fs::metadata(&saved).unwrap().permissions().mode() & 0o777;
    assert_eq!(actual, expected, "a new save must use the save creation mode (0644) after umask");
    assert_eq!(std::fs::read(saved).unwrap(), b"synthetic workbook bytes");
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(unix)]
#[test]
fn stale_temporary_file_does_not_block_save_or_get_removed() {
    let fixture = save_fixture("stale");
    let dir = fixture.path();
    let stale = dir.join("book.xlsx.sctmp");
    std::fs::write(&stale, b"stale contents").unwrap();
    let dest = dir.join("book.xlsx");
    write_file(dest.to_str().unwrap(), b"new").unwrap();
    assert_eq!(std::fs::read(dest).unwrap(), b"new");
    assert_eq!(std::fs::read(stale).unwrap(), b"stale contents");
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 2);
}

#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn planted_temporary_symlink_does_not_block_save_or_modify_its_target() {
    let fixture = save_fixture("planted");
    let dir = fixture.path();
    let victim = dir.join("victim.txt");
    std::fs::write(&victim, b"original").unwrap();
    let dest = dir.join("book.xlsx");
    let planted = dir.join("book.xlsx.sctmp");
    std::os::unix::fs::symlink(&victim, &planted).unwrap();
    write_file(dest.to_str().unwrap(), b"new").unwrap();
    assert_eq!(std::fs::read(victim).unwrap(), b"original");
    assert_eq!(std::fs::read(dest).unwrap(), b"new");
    assert!(std::fs::symlink_metadata(planted).unwrap().file_type().is_symlink());
}

#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn atomic_save_uses_the_pinned_parent_after_a_directory_swap() {
    let fixture = save_fixture("parent-swap");
    let dir = fixture.path();
    for sub in ["allowed/sub", "outside"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    std::fs::write(dir.join("outside/book.xlsx"), b"outside sentinel").unwrap();
    let roots = crate::file_access::AutomationRoots::new(None, Some(&dir.join("allowed"))).unwrap();
    let dest = dir.join("allowed/sub/book.xlsx");
    let (parent, name) = crate::file_access::write_parent(dest.to_str().unwrap(), roots.as_deref()).unwrap();
    std::fs::rename(dir.join("allowed/sub"), dir.join("allowed/retained-sub")).unwrap();
    std::os::unix::fs::symlink(dir.join("outside"), dir.join("allowed/sub")).unwrap();
    atomic_write(&parent, &name, b"inside saved", parent.metadata(&name)).unwrap();
    assert_eq!(std::fs::read(dir.join("outside/book.xlsx")).unwrap(), b"outside sentinel");
    assert_eq!(std::fs::read(dir.join("allowed/retained-sub/book.xlsx")).unwrap(), b"inside saved");
    assert_eq!(std::fs::read_dir(dir.join("outside")).unwrap().count(), 1);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn simultaneous_atomic_saves_do_not_share_temporary_names() {
    let fixture = save_fixture("parallel");
    let dir = fixture.path();
    let destination = dir.join("book.xlsx");
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        for n in 0..8u8 {
            let destination = &destination;
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                write_file(destination.to_str().unwrap(), &[n; 64]).unwrap();
            });
        }
    });
    let saved = std::fs::read(destination).unwrap();
    assert_eq!(saved.len(), 64);
    assert!(saved.iter().all(|v| *v == saved[0]));
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
}

/// An abandoned unique temp is preserved and a failed replacement removes only its own temp.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn save_ignores_an_abandoned_unique_temp_and_cleans_failed_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("book.xlsx");
    let abandoned_path = dir.path().join(".gridcraft-abandoned.sctmp");
    std::fs::write(&abandoned_path, b"abandoned").unwrap();
    write_file(dest.to_str().unwrap(), b"new").unwrap();
    assert_eq!(std::fs::read(&abandoned_path).unwrap(), b"abandoned");
    assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    let blocked = dir.path().join("directory.xlsx");
    std::fs::create_dir(&blocked).unwrap();
    std::fs::write(blocked.join("marker"), b"original").unwrap();
    assert!(write_file(blocked.to_str().unwrap(), b"new").is_err());
    assert_eq!(std::fs::read(blocked.join("marker")).unwrap(), b"original");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3, "failed persist cleans only its owned temp");
}

/// Concurrent saves leave one complete result and no temporary files.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn concurrent_saves_leave_one_complete_file() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("book.xlsx");
    let path = dest.to_str().unwrap().to_owned();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
    let handles: Vec<_> = (*b"ab")
        .into_iter()
        .map(|byte| {
            let path = path.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let bytes = vec![byte; 256 * 1024];
                barrier.wait();
                write_file(&path, &bytes)
            })
        })
        .collect();
    barrier.wait();
    for handle in handles {
        handle.join().unwrap().unwrap();
    }
    let bytes = std::fs::read(dest).unwrap();
    assert_eq!(bytes.len(), 256 * 1024);
    assert!(bytes.iter().all(|byte| *byte == b'a') || bytes.iter().all(|byte| *byte == b'b'));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// A denied directory write leaves the destination unchanged.
#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn save_to_read_only_directory_fails_without_changing_existing_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("book.xlsx");
    std::fs::write(&dest, b"original").unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
    // Privileged test runners can bypass directory permissions; do not claim to
    // exercise the denied-write path when the runner can create files there.
    let probe = dir.path().join("permission-probe");
    let bypasses_permissions = std::fs::write(&probe, b"probe").is_ok();
    let result = if bypasses_permissions { None } else { Some(write_file(dest.to_str().unwrap(), b"new")) };
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    if let Some(result) = result {
        assert!(result.is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

/// Windows attribute that opts a file out of content indexing.
#[cfg(windows)]
const FILE_ATTRIBUTE_NOT_CONTENT_INDEXED: u32 = 0x2000;

/// Creates a writable Windows file that opts out of content indexing.
#[cfg(windows)]
fn create_unindexed_file(path: &std::path::Path) {
    use std::os::windows::fs::MetadataExt;
    std::fs::write(path, b"original").unwrap();
    let status = std::process::Command::new("attrib.exe").arg("+I").arg(path).status().unwrap();
    assert!(status.success(), "failed to set content-indexing opt-out: {status}");
    assert_ne!(std::fs::metadata(path).unwrap().file_attributes() & FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, 0);
}

/// A successful replacement retains the original file's content-indexing opt-out.
#[cfg(windows)]
#[test]
fn save_preserves_windows_content_index_opt_out() {
    use std::os::windows::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("book.xlsx");
    create_unindexed_file(&dest);
    write_file(dest.to_str().unwrap(), b"new").unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    assert_ne!(std::fs::metadata(&dest).unwrap().file_attributes() & FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, 0);
}

/// Replacing a hidden Windows file retains its hidden attribute without adding an indexing opt-out.
#[cfg(windows)]
#[test]
fn save_preserves_windows_hidden_attribute() {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("book.xlsx");
    std::fs::write(&dest, b"original").unwrap();
    let status = std::process::Command::new("attrib.exe").arg("+H").arg(&dest).status().unwrap();
    assert!(status.success(), "failed to set hidden attribute: {status}");
    let prior = std::fs::metadata(&dest).unwrap().file_attributes();
    assert_ne!(prior & FILE_ATTRIBUTE_HIDDEN, 0);
    assert_eq!(prior & FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, 0);
    write_file(dest.to_str().unwrap(), b"new").unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    let after = std::fs::metadata(&dest).unwrap().file_attributes();
    assert_ne!(after & FILE_ATTRIBUTE_HIDDEN, 0);
    assert_eq!(after & FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, 0);
}

/// A temporarily locked destination can be replaced without losing its indexing opt-out.
#[cfg(windows)]
#[test]
fn save_retries_a_temporarily_locked_destination() {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("book.xlsx");
    create_unindexed_file(&dest);
    let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&dest).unwrap();
    let path = dest.to_str().unwrap().to_owned();
    let writer = std::thread::spawn(move || write_file(&path, b"new"));
    std::thread::sleep(std::time::Duration::from_millis(50));
    drop(lock);
    writer.join().unwrap().unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    assert_ne!(std::fs::metadata(&dest).unwrap().file_attributes() & FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, 0);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// An isolated restrictive umask does not remove bits from the destination mode.
#[cfg(not(target_arch = "wasm32"))]
#[cfg(unix)]
#[test]
fn save_preserves_mode_despite_restrictive_umask() {
    use std::os::unix::fs::PermissionsExt;
    const CHILD: &str = "GRIDCRAFT_SAVE_UMASK_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        // Isolate the process-wide umask so parallel tests cannot observe it.
        let status = std::process::Command::new("sh")
            .args(["-c", "umask 077; exec \"$@\"", "sh"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "io::tests::save_preserves_mode_despite_restrictive_umask"])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success(), "umask regression subprocess failed: {status}");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("shared.xlsx");
    std::fs::write(&dest, b"original").unwrap();
    std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o664)).unwrap();
    write_file(dest.to_str().unwrap(), b"new").unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o664);
}

/// Existing Unix restrictions are retained and new files are created conservatively.
#[cfg(not(target_arch = "wasm32"))]
#[cfg(unix)]
#[test]
fn save_keeps_the_destination_access_restrictions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("private.xlsx");
    std::fs::write(&dest, b"v1").unwrap();
    std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600)).unwrap();
    write_file(dest.to_str().unwrap(), b"v2").unwrap();
    let mode = std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    // The mode is set outright from the old file's, not through the umask: group and other access
    // it had stay as they were.
    for old in [0o640, 0o664] {
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(old)).unwrap();
        write_file(dest.to_str().unwrap(), b"v3").unwrap();
        assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777, old);
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "repeated saves leave no temporary files");
    // And a brand-new file is created with the restrictive, not permissive, default.
    let fresh = dir.path().join("new.xlsx");
    write_file(fresh.to_str().unwrap(), b"v").unwrap();
    let mode = std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777;
    assert!(mode & 0o022 == 0, "mode {mode:o}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "a new save leaves no temporary files");
}

/// A replacement keeps a different original group when the process can assign that group.
#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn save_restores_a_different_destination_group() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("shared.xlsx");
    std::fs::write(&dest, b"original").unwrap();
    let file = std::fs::File::open(&dest).unwrap();
    let original_gid = file.metadata().unwrap().gid();
    let groups = std::process::Command::new("id").arg("-G").output().unwrap();
    assert!(groups.status.success());
    let other_gid = String::from_utf8_lossy(&groups.stdout).split_whitespace().filter_map(|s| s.parse::<u32>().ok()).find(|gid| *gid != original_gid);
    let Some(other_gid) = other_gid else {
        eprintln!("skipped: no alternative group is available");
        return;
    };
    if std::os::unix::fs::fchown(&file, None, Some(other_gid)).is_err() {
        eprintln!("skipped: this runner cannot assign the alternative group");
        return;
    }
    drop(file);
    std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o640)).unwrap();
    write_file(dest.to_str().unwrap(), b"new").unwrap();
    let saved = std::fs::metadata(&dest).unwrap();
    assert_eq!(saved.gid(), other_gid);
    assert_eq!(saved.mode() & 0o777, 0o640);
    assert_eq!(std::fs::read(dest).unwrap(), b"new");
}

/// If an original group cannot be assigned, the new file never grants its group access bits.
#[cfg(target_os = "linux")]
#[test]
fn save_temp_drops_group_access_when_original_group_cannot_be_restored() {
    use std::os::unix::fs::MetadataExt;
    let Ok(prior) = std::fs::metadata("/etc/passwd") else {
        eprintln!("skipped: no usable reference file");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let probe = tempfile::tempfile_in(dir.path()).unwrap();
    if probe.metadata().unwrap().gid() == prior.gid() || std::os::unix::fs::fchown(&probe, None, Some(prior.gid())).is_ok() {
        eprintln!("skipped: this runner cannot demonstrate a denied group change");
        return;
    }
    let parent = cap_std::fs::Dir::open_ambient_dir(dir.path(), cap_std::ambient_authority()).unwrap();
    atomic_write(&parent, std::ffi::OsStr::new("book.xlsx"), b"new", Ok(cap_std::fs::Metadata::from_just_metadata(prior.clone()))).unwrap();
    let actual = std::fs::metadata(dir.path().join("book.xlsx")).unwrap();
    assert_ne!(actual.gid(), prior.gid());
    assert_eq!(actual.mode() & 0o7777, 0o600);
    assert_eq!(actual.mode() & 0o070, 0);
}

/// Without the old group, a saved file keeps the restrictive temporary mode.
#[cfg(not(target_arch = "wasm32"))]
#[cfg(unix)]
#[test]
fn restored_mode_keeps_restrictive_permissions_when_the_group_is_lost() {
    assert_eq!(super::restored_mode(0o100_664, true), Some(0o664));
    assert_eq!(super::restored_mode(0o100_664, false), None);
    assert_eq!(super::restored_mode(0o102_444, false), None, "leave the restrictive temporary mode; do not copy setgid");
    assert_eq!(super::restored_mode(0o104_755, false), None, "do not copy setuid or other-class access");
    assert_eq!(super::restored_mode(0o100_604, false), None, "members of a lost group must not gain the old other-class read access");
    assert_eq!(super::restored_mode(0o100_604, true), Some(0o604));
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(unix)]
#[test]
fn fresh_save_drops_group_and_other_write_under_a_permissive_umask() {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os("GRIDCRAFT_UMASK_CHILD").is_none() {
        // Re-run this test in a child shell whose umask is 0002.
        let exe = std::env::current_exe().unwrap();
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg("umask 0002 && exec \"$0\" --exact io::tests::fresh_save_drops_group_and_other_write_under_a_permissive_umask")
            .arg(exe)
            .env("GRIDCRAFT_UMASK_CHILD", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = std::env::temp_dir().join(format!("gridcraft-fs-safety-umask-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fresh = dir.join("new.xlsx");
    write_file(fresh.to_str().unwrap(), b"v").unwrap();
    let mode = std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(mode & 0o022 == 0, "mode {mode:o}");
}

/// The native reader refuses directories and missing paths.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn open_refuses_directories_and_unknowable_lengths() {
    let dir = tempfile::tempdir().unwrap();
    assert!(read_file(dir.path().to_str().unwrap()).is_err(), "a directory is not a regular file");
    assert!(read_file(dir.path().join("missing").to_str().unwrap()).is_err());
}

#[test]
fn html_export_refuses_an_outsized_grid_instead_of_growing_forever() {
    // #2387: the used rectangle alone bounds the output (every row writes the whole
    // column span), so a sparse sheet with one cell at A1 and another far right
    // 300 rows down is 4.9M cells → refused before a byte of `<td>` is written.
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(0, 0), gridcraft_core::Value::Text("start".into()));
    sh.set_value(CellRef::new(300, 16383), gridcraft_core::Value::Text("corner".into()));
    let err = to_html(&wb, 0).unwrap_err();
    assert!(err.to_string().contains("too tall × wide"), "{err}");
    // A normal sheet is fine.
    let mut ok = Workbook::new();
    ok.sheet_mut(0).unwrap().set_value(CellRef::new(5, 2), gridcraft_core::Value::Text("t".into()));
    assert!(to_html(&ok, 0).is_ok());
}

#[test]
fn html_export_embeds_images_as_data_uris() {
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().images.push(gridcraft_model::Image {
        id: 1,
        anchor: gridcraft_model::Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 72.0, height: 36.0, mode: Default::default() },
        data: vec![1, 2, 3].into(),
        mime: "image/png".into(),
        alt: "a \"logo\"".into(),
    });
    let html = to_html(&wb, 0).unwrap();
    assert!(
        html.contains("<img src=\"data:image/png;base64,AQID\" alt=\"a &quot;logo&quot;\" style=\"position:absolute;left:0px;top:0px;width:72px;height:36px\"></div></body>"),
        "{html}"
    );
    assert!(html.contains("<div style=\"position:relative\"><table"), "{html}");
    assert!(!to_html(&Workbook::new(), 0).unwrap().contains("<img"), "no images, no <img>");
}

#[test]
fn html_export_places_images_at_their_anchor_using_sheet_geometry() {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    sh.cols.insert(1, gridcraft_model::LineInfo { size: Some(100.0), ..Default::default() });
    sh.rows.insert(1, gridcraft_model::LineInfo { size: Some(30.0), ..Default::default() });
    sh.images.push(gridcraft_model::Image {
        id: 1,
        anchor: gridcraft_model::Anchor { cell: CellRef::new(3, 2), dx: 5.0, dy: 7.0, width: 10.0, height: 20.0, mode: Default::default() },
        data: vec![1].into(),
        mime: "image/png".into(),
        alt: String::new(),
    });
    sh.set_value(CellRef::new(1, 1), gridcraft_core::Value::Number(1.0));
    let html = to_html(&wb, 0).unwrap();
    // The table starts at B2; the picture is at C4: one 100 px column and two rows (30 + 20) further on.
    assert!(html.contains("<col style=\"width:100px\">"), "{html}");
    assert!(html.contains("<tr style=\"height:30px\">"), "{html}");
    assert!(html.contains("left:105px;top:57px;width:10px;height:20px"), "{html}");
}

fn book_with_picture(anchor: &str, cell_at: (u32, u32)) -> Workbook {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(cell_at.0, cell_at.1), gridcraft_core::Value::Number(1.0));
    sh.images.push(gridcraft_model::Image {
        id: 1,
        anchor: gridcraft_model::Anchor {
            cell: CellRef::parse(anchor).unwrap(),
            dx: 0.0,
            dy: 0.0,
            width: 10.0,
            height: 10.0,
            mode: Default::default(),
        },
        data: vec![1].into(),
        mime: "image/png".into(),
        alt: String::new(),
    });
    wb
}

#[test]
fn html_export_places_images_past_hidden_columns_and_rows() {
    let mut wb = book_with_picture("C3", (0, 0));
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(2, 2), gridcraft_core::Value::Number(2.0));
    sh.cols.insert(1, gridcraft_model::LineInfo { hidden: true, ..Default::default() });
    sh.rows.insert(1, gridcraft_model::LineInfo { hidden: true, ..Default::default() });
    let html = to_html(&wb, 0).unwrap();
    // Column B and row 2 take no room: C3 is one default column and row from A1.
    assert_eq!(html.matches("<col ").count(), 2, "{html}");
    assert_eq!(html.matches("<tr ").count(), 2, "{html}");
    assert!(html.contains("left:64px;top:20px"), "{html}");
}

#[test]
fn html_export_places_images_above_and_left_of_the_table() {
    let html = to_html(&book_with_picture("A1", (2, 2)), 0).unwrap();
    // The table starts at C3, so a picture at A1 sits before it instead of failing.
    assert!(html.contains("left:-128px;top:-40px"), "{html}");
}

#[test]
fn html_export_marks_right_to_left_sheets() {
    use gridcraft_core::Value;
    use gridcraft_model::HAlign;
    let wb = book(true, &[("A1", Value::text("Hello!"), HAlign::General), ("B1", Value::Number(-5.0), HAlign::General)]);
    let html = to_html(&wb, 0).unwrap();
    assert!(html.contains("<body><table dir=\"rtl\">"), "{html}");
    assert!(html.contains("<td style=\"\" dir=\"auto\">Hello!</td>"), "Latin text keeps its own direction: {html}");
    assert!(html.contains("<td style=\"text-align:left;\" dir=\"ltr\">-5</td>"), "numbers mirror to the left and keep their sign in front: {html}");
    let clip = copied(&wb, "A1:B1");
    assert!(clip.starts_with("<table dir=\"rtl\" style="), "{clip}");
    assert_eq!(clip.matches("dir=\"auto\"").count(), 1, "{clip}");
    assert!(clip.contains("text-align:left;\" dir=\"ltr\">-5</td>"), "{clip}");

    let ltr = book(false, &[("A1", Value::text("Hello!"), HAlign::General)]);
    assert!(to_html(&ltr, 0).unwrap().contains("<body><table><tr>"));
    assert!(copied(&ltr, "A1").starts_with("<table style="));
}

#[test]
fn html_export_lets_arabic_general_text_align_by_direction() {
    use gridcraft_core::Value;
    use gridcraft_model::HAlign;
    let wb = book(
        false,
        &[
            ("A1", Value::text("مرحبا!"), HAlign::General),
            ("B1", Value::text("שלום"), HAlign::Left),
            ("C1", Value::text("مرحبا"), HAlign::Center),
            ("D1", Value::text("Hello"), HAlign::General),
        ],
    );
    let html = to_html(&wb, 0).unwrap();
    assert!(html.contains("<td style=\"\" dir=\"auto\">مرحبا!</td>"), "General Arabic text aligns by its direction: {html}");
    assert!(html.contains("<td style=\"text-align:left;\" dir=\"auto\">שלום</td>"), "explicit alignment stays: {html}");
    assert!(html.contains("<td style=\"text-align:center;\" dir=\"auto\">مرحبا</td>"), "{html}");
    assert!(html.contains("<td style=\"text-align:left;\">Hello</td>"), "{html}");
    assert!(html.contains("<body><table><tr>"), "a left-to-right sheet has no table direction: {html}");

    let clip = copied(&wb, "A1:D1");
    let cells: Vec<&str> = clip.split("<td ").skip(1).collect();
    assert_eq!(cells.len(), 4, "{clip}");
    assert!(cells[0].contains("dir=\"auto\"") && !cells[0].contains("text-align"), "{clip}");
    assert!(cells[1].contains("text-align:left;") && cells[1].contains("dir=\"auto\""), "{clip}");
    assert!(cells[3].contains("text-align:left;") && !cells[3].contains("dir="), "{clip}");
}

#[test]
fn html_export_of_latin_ltr_sheet_is_unchanged() {
    use gridcraft_core::Value;
    use gridcraft_model::HAlign;
    let mut wb = book(
        false,
        &[
            ("A1", Value::text("Name"), HAlign::General),
            ("B1", Value::text("Qty"), HAlign::Center),
            ("A2", Value::text("Apples & <pears>"), HAlign::General),
            ("B2", Value::Number(3.0), HAlign::General),
            ("A3", Value::text("Total"), HAlign::Right),
        ],
    );
    wb.sheet_mut(0).unwrap().merges.push(RangeRef::parse("A3:B3").unwrap());
    assert_eq!(
        to_html(&wb, 0).unwrap(),
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Sheet1</title><style>table{border-collapse:collapse;font-family:Calibri,Carlito,Arial,sans-serif;font-size:11pt}td{border:1px solid #d4d4d4;padding:2px 4px;white-space:nowrap}</style></head><body><table>\
             <tr><td style=\"text-align:left;\">Name</td><td style=\"text-align:center;\">Qty</td></tr>\
             <tr><td style=\"text-align:left;\">Apples &amp; &lt;pears&gt;</td><td style=\"text-align:right;\">3</td></tr>\
             <tr><td style=\"text-align:right;\" rowspan=\"1\" colspan=\"2\">Total</td></tr>\
             </table></body></html>"
    );
    let cell = "border:1px solid #d4d4d4;padding:2px 4px;white-space:pre-wrap;";
    assert_eq!(
        copied(&wb, "A1:B2"),
        format!(
            "<table style=\"border-collapse:collapse;font-family:Calibri,Carlito,Arial,sans-serif;font-size:11pt\">\
                 <tr><td style=\"{cell}text-align:left;\">Name</td><td style=\"{cell}text-align:center;\">Qty</td></tr>\
                 <tr><td style=\"{cell}text-align:left;\">Apples &amp; &lt;pears&gt;</td><td style=\"{cell}text-align:right;\">3</td></tr></table>"
        )
    );
}

#[test]
fn html_export_collapses_hidden_columns_and_keeps_the_table_slots() {
    use gridcraft_core::Value;
    use gridcraft_model::{HAlign, LineInfo};

    let mut wb = book(
        false,
        &[
            ("A1", Value::text("Left"), HAlign::General),
            ("B1", Value::text("Hidden column value"), HAlign::General),
            ("C1", Value::text("Right"), HAlign::General),
            ("A2", Value::text("Omitted row"), HAlign::General),
            ("A3", Value::text("Across A and B"), HAlign::General),
            ("C3", Value::text("After merge"), HAlign::General),
        ],
    );
    let sh = wb.sheet_mut(0).unwrap();
    sh.rows.insert(1, LineInfo { hidden: true, ..Default::default() });
    sh.merges.push(RangeRef::parse("A3:B3").unwrap());
    let visible = to_html(&wb, 0).unwrap();

    wb.sheet_mut(0).unwrap().cols.insert(1, LineInfo { hidden: true, ..Default::default() });
    let hidden = to_html(&wb, 0).unwrap();
    let columns = "<colgroup><col><col style=\"visibility:collapse;width:0\"><col></colgroup>";
    assert!(hidden.contains(&format!("<table>{columns}<tr>")), "{hidden}");
    assert_eq!(hidden.replacen(columns, "", 1), visible);
    assert_eq!(hidden.matches("<tr>").count(), 2);
    let cells: Vec<_> = hidden.split("<td ").skip(1).map(|cell| cell.split_once("</td>").unwrap().0.split_once('>').unwrap()).collect();
    let values: Vec<_> = cells.iter().map(|&(_, text)| text).collect();
    assert_eq!(values, ["Left", "Hidden column value", "Right", "Across A and B", "After merge"]);
    assert!(cells[3].0.contains("colspan=\"2\""), "{hidden}");
}

#[test]
fn html_export_fails_instead_of_dropping_cells_past_the_row_limit() {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(0, 0), gridcraft_core::Value::text("near"));
    sh.set_value(CellRef::new(149_999, 0), gridcraft_core::Value::text("far"));
    assert!(save_bytes(&wb, "book.html").is_err());
    let sh = wb.sheet_mut(0).unwrap();
    sh.remove_cell(CellRef::new(149_999, 0));
    sh.set_value(CellRef::new(100_000, 0), gridcraft_core::Value::text("far"));
    let html = String::from_utf8(save_bytes(&wb, "book.html").unwrap()).unwrap();
    assert!(html.contains(">near</td>") && html.contains(">far</td>"));
}

#[test]
fn macros_are_saved_only_into_xlsm() {
    let mut wb = Workbook::new();
    wb.vba_project = Some(b"vba".to_vec().into());
    let has_macros = |path: &str| {
        let bytes = save_bytes(&wb, path).unwrap();
        gridcraft_xlsx::read_xlsx(&bytes).unwrap().0.vba_project.is_some()
    };
    assert!(has_macros("book.xlsm"));
    assert!(has_macros("BOOK.XLSM"));
    assert!(!has_macros("book.xlsx"), "an .xlsx never carries a VBA project");
    assert!(has_macros("book.xltm"), "a macro-enabled template keeps the VBA project");
    assert!(!has_macros("book.xltx"), "a macro-free template never carries a VBA project");
    assert!(wb.vba_project.is_some(), "the open workbook keeps its macros");
}

#[test]
fn csv_named_history_does_not_get_the_reserved_sheet_name() {
    for file in ["History.csv", "hIsToRy.csv", "history.tsv"] {
        let (wb, _) = open_bytes(file, b"1\n").unwrap();
        let name = wb.sheets[0].name.clone();
        assert!(wb.check_sheet_name(&name, Some(0)).is_ok(), "{file} opened as {name:?}");
    }
    let (wb, _) = open_bytes("Sales.csv", b"1\n").unwrap();
    assert_eq!(wb.sheets[0].name, "Sales");
}

#[test]
fn csv_and_text_open_read_day_first_dates_and_report_a_guessed_order() {
    let may = gridcraft_core::date::serial_from_ymd(gridcraft_core::DateSystem::D1900, 2026, 5, 31).unwrap();
    let april = gridcraft_core::date::serial_from_ymd(gridcraft_core::DateSystem::D1900, 2026, 4, 3).unwrap();
    for file in ["dates.csv", "dates.txt"] {
        let (wb, warnings) = open_bytes(file, b"When\n31/05/2026\n03/04/2026\n").unwrap();
        assert_eq!(wb.sheet(0).unwrap().value(CellRef::new(1, 0)), gridcraft_core::Value::Number(may), "{file}");
        assert_eq!(wb.sheet(0).unwrap().value(CellRef::new(2, 0)), gridcraft_core::Value::Number(april), "{file}");
        assert!(warnings.is_empty(), "{file}: {warnings:?}");
    }
    let (_, warnings) = open_bytes("ambiguous.csv", b"When\n03/04/2026\n12/01/2026\n").unwrap();
    assert!(warnings.iter().any(|w| w.contains("column A") && w.contains("ambiguous")), "{warnings:?}");
}

/// A save that can't be put in place (here a folder already has the workbook's name, as
/// with a file another app holds locked) fails without leaving any unique temporary file behind.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn failed_save_leaves_no_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("Book1.xlsx");
    std::fs::create_dir(&blocked).unwrap();
    assert!(write_file(blocked.to_str().unwrap(), b"workbook").is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "the temporary file is removed");
    // An ordinary save still works and leaves only the workbook.
    let ok = dir.path().join("Book2.xlsx");
    write_file(ok.to_str().unwrap(), b"workbook").unwrap();
    assert_eq!(std::fs::read(&ok).unwrap(), b"workbook");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

/// A save replaces an existing workbook with exactly the new bytes, and a save into a folder
/// that doesn't exist fails without creating anything. The flush to disk before the rename is
/// not covered: a power loss can't be simulated in a unit test.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn save_writes_exact_bytes_and_fails_cleanly_without_a_folder() {
    let dir = std::env::temp_dir().join(format!("gridcraft-write-exact-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dest = dir.join("Book.xlsx");
    std::fs::write(&dest, b"old workbook that is longer than the new one").unwrap();
    let bytes: Vec<u8> = (0..=255u8).cycle().take(100_000).collect();
    write_file(dest.to_str().unwrap(), &bytes).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), bytes);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "a successful save leaves no temporary files");
    let missing = dir.join("no-such-folder").join("Book.xlsx");
    assert!(write_file(missing.to_str().unwrap(), b"x").is_err());
    assert!(!dir.join("no-such-folder").exists());
    assert_eq!(std::fs::read(&dest).unwrap(), bytes, "the existing workbook is untouched");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "a failed save leaves no temporary files");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Only "this file system cannot flush" errors are tolerated when syncing a saved file.
/// The fallback on a real network mount is not tested.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn full_sync_tolerates_only_unsupported_errors() {
    use std::io::{Error, ErrorKind};
    assert_eq!(full_sync_unsupported(&Error::from_raw_os_error(25)), cfg!(unix));
    assert!(full_sync_unsupported(&Error::from(ErrorKind::Unsupported)));
    assert!(!full_sync_unsupported(&Error::from(ErrorKind::PermissionDenied)));
    assert!(!full_sync_unsupported(&Error::from(ErrorKind::StorageFull)));
    assert!(!full_sync_unsupported(&Error::from_raw_os_error(28)), "ENOSPC on Linux");
    assert!(!full_sync_unsupported(&Error::from_raw_os_error(5)), "EIO");
}

/// Apple's ENOTSUP is 45 (EOPNOTSUPP is 102), and std maps only the latter to
/// `ErrorKind::Unsupported`: F_FULLFSYNC refused with ENOTSUP must still save. On Linux, 45 is
/// EL2NSYNC and stays a failed save. On FreeBSD and other BSDs, 45 is ENOTSUP (the same value as
/// EOPNOTSUPP), so this host's std reports `ErrorKind::Unsupported` and the flush is tolerated
/// even when the `apple` flag is false — which is the real helper's behaviour on those systems.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn full_sync_tolerates_apple_enotsup() {
    use std::io::{Error, ErrorKind};
    let enotsup = Error::from_raw_os_error(45);
    assert!(flush_unsupported_on(&enotsup, true, true), "ENOTSUP on Apple");
    let host_maps_45_unsupported = enotsup.kind() == ErrorKind::Unsupported;
    assert_eq!(flush_unsupported_on(&enotsup, true, false), host_maps_45_unsupported, "45 on other Unix");
    assert_eq!(flush_unsupported_on(&enotsup, false, false), host_maps_45_unsupported, "45 on Windows");
    assert!(flush_unsupported_on(&Error::from_raw_os_error(25), true, true), "ENOTTY on Apple");
    assert!(!flush_unsupported_on(&Error::from_raw_os_error(5), true, true), "EIO on Apple");
    assert!(!flush_unsupported_on(&Error::from_raw_os_error(28), true, true), "ENOSPC on Apple");
}

/// The real helper on an Apple host: a raw ENOTSUP from F_FULLFSYNC is tolerated.
#[cfg(target_vendor = "apple")]
#[test]
fn full_sync_tolerates_raw_enotsup_on_apple() {
    assert!(full_sync_unsupported(&std::io::Error::from_raw_os_error(45)));
}

/// While a script runs (#2178), file reads and writes are refused whatever command or
/// parameter asked for them; nesting and dropping the sandbox restore access.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn script_sandbox_refuses_file_access_until_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("in.csv");
    std::fs::write(&existing, b"a,b\n").unwrap();
    let (existing, out) = (existing.to_string_lossy().to_string(), dir.path().join("out.xlsx").to_string_lossy().to_string());
    {
        let _outer = ScriptSandbox::enter();
        {
            let _inner = ScriptSandbox::enter();
            assert!(read_file(&existing).is_err());
        }
        assert!(read_file(&existing).is_err(), "the outer sandbox still holds");
        assert!(write_file(&out, b"leak").is_err());
        assert!(!std::path::Path::new(&out).exists());
    }
    assert_eq!(read_file(&existing).unwrap(), b"a,b\n");
    write_file(&out, b"ok").unwrap();
}

/// The guard's drop lowers the counter of the thread it runs on, so it must not move between threads:
/// naming the trait's method is ambiguous (a compile error) if `ScriptSandbox` is `Send`.
#[test]
fn script_sandbox_is_not_send() {
    trait AmbiguousIfSend<A> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSend<()> for T {}
    struct IsSend;
    impl<T: ?Sized + Send> AmbiguousIfSend<IsSend> for T {}
    <ScriptSandbox as AmbiguousIfSend<_>>::check();
}

/// A minimal compound (CFB/OLE2) file — FAT in sector 0, directory in sector 1 — holding a
/// root entry and the given stream names.
fn cfb(streams: &[&str]) -> Vec<u8> {
    let mut b = vec![0u8; 512 * 3];
    let mut put = |at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
    put(0, &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    put(30, &9u16.to_le_bytes());
    put(44, &1u32.to_le_bytes());
    put(48, &1u32.to_le_bytes());
    put(68, &0xFFFF_FFFEu32.to_le_bytes());
    for i in 1..109 {
        put(76 + i * 4, &0xFFFF_FFFFu32.to_le_bytes());
    }
    put(512, &0xFFFF_FFFDu32.to_le_bytes());
    put(516, &0xFFFF_FFFEu32.to_le_bytes());
    for (k, name) in std::iter::once("Root Entry").chain(streams.iter().copied()).enumerate() {
        let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        put(1024 + k * 128, &units);
        put(1024 + k * 128 + 64, &(units.len() as u16 + 2).to_le_bytes());
    }
    b
}

/// Cut-list rows as a CAD/CAM program exports them: `;`-separated, CRLF, part codes in the last
/// two columns, a part name containing a comma.
const CUT_LIST: &str = "1;511;184;P3_L1_led;2162PE;16;1MM_2162PE;1MM_2162PE;;;1244121406FB;\r\n\
                            1;562.5;510;Komoda, lijevo;2162PE;19;1MM_2162PE;;;;12441214071A;124412140710\r\n";

#[test]
fn csv_save_keeps_the_separator_it_was_opened_with() {
    let (wb, _) = open_bytes("cut list.csv", CUT_LIST.as_bytes()).unwrap();
    assert_eq!(wb.csv_delimiter, Some(b';'));
    assert_eq!(String::from_utf8(save_bytes(&wb, "cut list.csv").unwrap()).unwrap(), CUT_LIST);
    // Save As another .csv name keeps it too; a comma file stays a comma file (quoting only
    // fields that contain the separator in use).
    assert_eq!(String::from_utf8(save_bytes(&wb, "copy.CSV").unwrap()).unwrap(), CUT_LIST);
    let commas = "\"Komoda, lijevo\",b\r\n1,x;y\r\n";
    let (wb, _) = open_bytes("plain.csv", commas.as_bytes()).unwrap();
    assert_eq!(String::from_utf8(save_bytes(&wb, "plain.csv").unwrap()).unwrap(), commas);
    // A tab-separated file named .csv round-trips with tabs.
    let tabs = "a\tb\r\n1\t2\r\n";
    let (wb, _) = open_bytes("tabs.csv", tabs.as_bytes()).unwrap();
    assert_eq!(String::from_utf8(save_bytes(&wb, "tabs.csv").unwrap()).unwrap(), tabs);
}

#[test]
fn csv_without_trailing_fields_and_fresh_exports_keep_their_used_bounds() {
    use gridcraft_core::Value;

    for source in ["a;b\r\nc;d\r\n", "a;;b\r\nc;;d\r\n"] {
        let (wb, _) = open_bytes("source.csv", source.as_bytes()).unwrap();
        assert_eq!(save_bytes(&wb, "source.csv").unwrap(), source.as_bytes());
    }
    let mut fresh = Workbook::new();
    let sh = fresh.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(0, 0), Value::text("a"));
    sh.set_value(CellRef::new(0, 2), Value::text("c"));
    assert_eq!(save_bytes(&fresh, "fresh.csv").unwrap(), b"a,,c\r\n");
    assert_eq!(save_bytes(&fresh, "fresh.tsv").unwrap(), b"a\t\tc\r\n");
}

/// #1446: File › Open honours Excel's `sep=` first line; saved again, the file opens in the same
/// columns. A `.txt` file is read with tabs, so its `sep=` line stays data.
#[test]
fn csv_open_honours_a_sep_line_and_saves_a_file_that_reopens_in_columns() {
    let (wb, _) = open_bytes("parts.csv", b"sep=|\r\nPart|Note\r\n1|a,b\r\n").unwrap();
    let sh = wb.sheet(0).unwrap();
    let text = |a: &str| sh.value(CellRef::parse(a).unwrap()).as_text().map(str::to_string);
    assert_eq!((text("A1"), text("B1"), text("B2")), (Some("Part".into()), Some("Note".into()), Some("a,b".into())));
    let saved = save_bytes(&wb, "parts.csv").unwrap();
    assert_eq!(String::from_utf8(saved.clone()).unwrap(), "Part,Note\r\n1,\"a,b\"\r\n");
    let (again, _) = open_bytes("parts.csv", &saved).unwrap();
    assert_eq!(again.sheet(0).unwrap().value(CellRef::parse("B2").unwrap()).as_text(), Some("a,b"));
    // `sep=;` keeps its semicolons, as a semicolon file does.
    let (semi, _) = open_bytes("semi.csv", b"sep=;\r\na;b\r\n").unwrap();
    assert_eq!(save_bytes(&semi, "semi.csv").unwrap(), b"a;b\r\n");
    let (txt, _) = open_bytes("list.txt", b"sep=|\r\na\tb\r\n").unwrap();
    assert_eq!(txt.sheet(0).unwrap().value(CellRef::new(0, 0)).as_text(), Some("sep=|"));
}

/// A first cell that reads like a `sep=` line needs one of its own only in a CSV. A `.tsv` is read
/// with tabs given, so a `sep=` line there would come back as an extra row above the data.
#[test]
fn csv_save_names_its_delimiter_when_reopening_would_pick_another() {
    let cells = |wb: &Workbook| {
        let sh = wb.sheet(0).unwrap();
        (0..2).map(|c| sh.value(CellRef::new(0, c)).as_text().map(str::to_string)).collect::<Vec<_>>()
    };
    // Read with `;`; saved, `a,b` loses its quotes and the line has one comma and one semicolon,
    // which detection alone would read as comma-separated.
    let (wb, _) = open_bytes("tie.csv", b"sep=;\r\n\"a,b\";x\r\n").unwrap();
    let saved = save_bytes(&wb, "tie.csv").unwrap();
    assert_eq!(saved, b"sep=;\r\na,b;x\r\n");
    assert_eq!(cells(&open_bytes("tie.csv", &saved).unwrap().0), [Some("a,b".into()), Some("x".into())]);
    // `|` is saved as commas; semicolons in the values would make detection pick `;`.
    let (wb, _) = open_bytes("pipe.csv", b"sep=|\r\na;b;c|d;e;f\r\n").unwrap();
    let saved = save_bytes(&wb, "pipe.csv").unwrap();
    assert_eq!(saved, b"sep=,\r\na;b;c,d;e;f\r\n");
    assert_eq!(cells(&open_bytes("pipe.csv", &saved).unwrap().0), [Some("a;b;c".into()), Some("d;e;f".into())]);
}

#[test]
fn tsv_save_writes_no_sep_line_and_reopens_in_place() {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(0, 0), gridcraft_core::Value::text("sep=;"));
    sh.set_value(CellRef::new(1, 0), gridcraft_core::Value::text("x"));
    let saved = save_bytes(&wb, "list.tsv").unwrap();
    assert_eq!(saved, b"sep=;\r\nx\r\n");
    let (again, _) = open_bytes("list.tsv", &saved).unwrap();
    let text = |r: u32| again.sheet(0).unwrap().value(CellRef::new(r, 0)).as_text().map(str::to_string);
    assert_eq!((text(0), text(1)), (Some("sep=;".into()), Some("x".into())));
    // Saved as CSV, the same sheet keeps its protective line, which reading drops again.
    let csv = save_bytes(&wb, "list.csv").unwrap();
    assert_eq!(csv, b"sep=,\r\nsep=;\r\nx\r\n");
    let (again, _) = open_bytes("list.csv", &csv).unwrap();
    assert_eq!(again.sheet(0).unwrap().value(CellRef::new(0, 0)).as_text(), Some("sep=;"));
}

#[test]
fn csv_save_of_a_workbook_not_read_from_csv_uses_commas() {
    let mut wb = Workbook::new();
    if let Some(sh) = wb.sheet_mut(0) {
        sh.set_value(CellRef::new(0, 0), gridcraft_core::Value::text("a"));
        sh.set_value(CellRef::new(0, 1), gridcraft_core::Value::Number(1.0));
    }
    assert_eq!(save_bytes(&wb, "new.csv").unwrap(), b"a,1\r\n");
    // Through .xlsx the CSV origin is gone, as in Excel.
    let (from_csv, _) = open_bytes("cut list.csv", CUT_LIST.as_bytes()).unwrap();
    let (reopened, _) = open_bytes("book.xlsx", &save_bytes(&from_csv, "book.xlsx").unwrap()).unwrap();
    assert_eq!(reopened.csv_delimiter, None);
    assert!(String::from_utf8(save_bytes(&reopened, "again.csv").unwrap()).unwrap().starts_with("1,511,184,"));
    // A .tsv/.txt saved as .csv gets commas; as .tsv it keeps tabs.
    let (tsv, _) = open_bytes("list.txt", b"a\tb\r\n").unwrap();
    assert_eq!(save_bytes(&tsv, "list.csv").unwrap(), b"a,b\r\n");
    assert_eq!(save_bytes(&tsv, "list.tsv").unwrap(), b"a\tb\r\n");
}

#[test]
fn encrypted_workbook_is_reported_not_misread() {
    let file = gridcraft_xlsx::testing::encrypt_workbook(b"package", "pw");
    let msg = open_bytes("secret.xlsx", &file).unwrap_err().to_string();
    assert!(msg.contains(PASSWORD_REQUIRED), "got: {msg}");
    assert!(!msg.contains("zip"), "must not surface the zip error: {msg}");
    // A compound file naming the streams but unreadable is damage: no password is asked for,
    // and none helps.
    let file = cfb(&["EncryptionInfo", "EncryptedPackage"]);
    for password in [None, Some("pw")] {
        let msg = open_bytes_with_password("secret.xlsx", &file, password).unwrap_err().to_string();
        assert!(msg.contains("damaged") && !msg.contains(PASSWORD_REQUIRED), "got: {msg}");
    }
}

#[test]
fn encryption_no_password_opens_is_reported_without_asking_for_one() {
    let info: &[u8] = &[3, 0, 2, 0, 4, 0, 0, 0]; // Standard header flags: RC4, not AES
    let file = gridcraft_xlsx::testing::compound_file(&[("EncryptionInfo", info), ("EncryptedPackage", &[0; 8])]);
    let msg = open_bytes("rc4.xlsx", &file).unwrap_err().to_string();
    assert!(msg.contains("RC4") && !msg.contains(PASSWORD_REQUIRED), "got: {msg}");
    let irm = gridcraft_xlsx::testing::compound_file(&[("EncryptedPackage", &[0; 8])]);
    let msg = open_bytes("irm.xlsx", &irm).unwrap_err().to_string();
    assert!(msg.contains("rights-management") && !msg.contains("damaged"), "got: {msg}");
}

#[test]
fn other_compound_files_are_not_called_encrypted() {
    let err = open_bytes("old.doc", &cfb(&["WordDocument", "\u{5}SummaryInformation"])).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("not an Excel workbook"), "got: {msg}");
    assert!(!msg.contains("password"), "got: {msg}");
}

/// Save As CSV/TSV writes cells as displayed: number formats applied, formula results,
/// whole values in narrow columns (never `#####`), quoting unchanged.
#[test]
fn csv_writes_displayed_text() {
    use gridcraft_core::{CellError, Value};
    use gridcraft_model::{Cell, Formula, LineInfo, NumFmt, StyleId};
    let mut wb = Workbook::new();
    let mut styled = |code: &str| wb.styles.derive(StyleId::DEFAULT, |s| s.num_fmt = NumFmt::new(code));
    let (date, money, pct, frac, text, fixed, thousands) =
        (styled("yyyy-mm-dd"), styled("$#,##0.00"), styled("0.0%"), styled("# ?/?"), styled("@"), styled("0.00"), styled("#,##0"));
    let sh = wb.sheet_mut(0).unwrap();
    let cells = [
        ("A1", Cell { value: Value::Number(46023.0), formula: None, style: date, py: None }),
        ("B1", Cell { value: Value::Number(1234.5), formula: None, style: money, py: None }),
        ("C1", Cell { value: Value::Number(0.125), formula: None, style: pct, py: None }),
        ("D1", Cell { value: Value::Number(1.5), formula: None, style: frac, py: None }),
        ("E1", Cell { value: Value::text("007"), formula: None, style: text, py: None }),
        ("F1", Cell { value: Value::Error(CellError::NA), formula: None, style: money, py: None }),
        ("G1", Cell { value: Value::Bool(true), formula: None, style: StyleId::DEFAULT, py: None }),
        ("A2", Cell { value: Value::Number(46024.0), style: date, ..Cell::formula(Formula::new("A1+1")) }),
        ("B2", Cell { value: Value::Number(12345678.9), formula: None, style: fixed, py: None }),
        ("C2", Cell { value: Value::Number(-0.25), formula: None, style: StyleId::DEFAULT, py: None }),
        ("D2", Cell { value: Value::Number(1234567.0), formula: None, style: thousands, py: None }),
    ];
    for (a, c) in cells {
        sh.set_cell(CellRef::parse(a).unwrap(), c);
    }
    // Column B is far too narrow for its numbers: the grid shows #####, the file must not.
    sh.cols.insert(1, LineInfo { size: Some(1.0), ..Default::default() });
    sh.show_formulas = true;
    let csv = String::from_utf8(save_bytes(&wb, "out.csv").unwrap()).unwrap();
    assert_eq!(csv, "2026-01-01,\"$1,234.50\",12.5%,1 1/2,007,#N/A,TRUE\r\n2026-01-02,12345678.90,-0.25,\"1,234,567\",,,\r\n");
    let tsv = String::from_utf8(save_bytes(&wb, "out.tsv").unwrap()).unwrap();
    assert!(tsv.starts_with("2026-01-01\t$1,234.50\t12.5%\t"), "{tsv}");
}

#[test]
fn delimited_exports_preserve_general_precision_and_explicit_number_formats() {
    use gridcraft_core::Value;
    use gridcraft_model::{Cell, NumFmt, StyleId};
    let mut workbook = Workbook::new();
    let scientific = workbook.styles.derive(StyleId::DEFAULT, |style| style.num_fmt = NumFmt::new("0.00E+00"));
    let sheet = workbook.sheet_mut(0).unwrap();
    sheet.set_cell(CellRef::new(0, 0), Cell { value: Value::Number(124412140710.0), ..Default::default() });
    sheet.set_cell(CellRef::new(0, 1), Cell { value: Value::Number(1.23456789012345), ..Default::default() });
    sheet.set_cell(CellRef::new(0, 2), Cell { value: Value::Number(124412140710.0), style: scientific, ..Default::default() });
    // Every integer below 1e16 that f64 holds (also 2^53 and the even integers above it) keeps
    // every digit; larger numbers keep the shortest digits that read back as the same value,
    // and a number `&` would write with an exponent is written out in full, so reopening the
    // file can't give it a scientific format that then rounds it on the next save.
    let cells = [
        (1234567890123456.0, "1234567890123456"),
        (-9007199254740991.0, "-9007199254740991"),
        (9007199254740992.0, "9007199254740992"),
        (9007199254740994.0, "9007199254740994"),
        (9123456789012346.0, "9123456789012346"),
        (-9999999999999998.0, "-9999999999999998"),
        (12345678901234567.0, "12345678901234568"),
        (1e20, "100000000000000000000"),
        (1e15 - 0.5, "999999999999999.5"),
        (1.0 / 3.0 * 1e-6, "0.000000333333333333333"),
        (1.23456789012346e-10, "0.000000000123456789012346"),
    ];
    for (col, (n, _)) in cells.iter().enumerate() {
        sheet.set_cell(CellRef::new(0, col as u32 + 3), Cell { value: Value::Number(*n), ..Default::default() });
    }
    for (path, separator) in [("data.csv", ","), ("data.tsv", "\t")] {
        let output = String::from_utf8(save_bytes(&workbook, path).unwrap()).unwrap();
        let tail: Vec<&str> = cells.iter().map(|(_, text)| *text).collect();
        assert_eq!(output, format!("124412140710{s}1.23456789012345{s}1.24E+11{s}{}\r\n", tail.join(separator), s = separator));
        // Reopening the file and saving it again changes nothing.
        let (reopened, _) = open_bytes(path, output.as_bytes()).unwrap();
        assert_eq!(String::from_utf8(save_bytes(&reopened, path).unwrap()).unwrap(), output);
    }
}

/// A number shown as General is written as `&` converts it (15 significant digits), whatever
/// colour, sections or literals the format adds, and in a Text cell. Excel writes the cell
/// display (`1.24412E+11`, `0.333333333`); GridCraft keeps the digits so part codes survive
/// (integers below 1e16 keep all their digits, and nothing gets an exponent; see the test above).
#[test]
fn delimited_exports_write_general_numbers_as_text_converts_them() {
    use gridcraft_core::Value;
    use gridcraft_model::{Cell, NumFmt, StyleId};
    let mut wb = Workbook::new();
    let mut styled = |code: &str| wb.styles.derive(StyleId::DEFAULT, |s| s.num_fmt = NumFmt::new(code));
    let (blue, signed, red, text, unit) =
        (styled("[Blue]General"), styled("General;-General"), styled("General;[Red]-General"), styled("@"), styled("General\" mm\""));
    let code = 124412140710.0;
    let sh = wb.sheet_mut(0).unwrap();
    let cells = [
        (Value::Number(1.0 / 3.0), StyleId::DEFAULT),
        (Value::Number(0.1 + 0.2), StyleId::DEFAULT),
        (Value::Number(1e20), StyleId::DEFAULT),
        (Value::Number(code), blue),
        (Value::Number(9007199254740994.0), blue),
        (Value::Number(-1.0 / 3.0), blue),
        (Value::Number(-code), signed),
        (Value::Number(-code), red),
        (Value::Number(code), text),
        (Value::Number(code), unit),
    ];
    for (col, (value, style)) in cells.into_iter().enumerate() {
        sh.set_cell(CellRef::new(0, col as u32), Cell { value, formula: None, py: None, style });
    }
    for (path, sep) in [("out.csv", ","), ("out.txt", "\t")] {
        let output = String::from_utf8(save_bytes(&wb, path).unwrap()).unwrap();
        let expected = [
            "0.333333333333333",
            "0.3",
            "100000000000000000000",
            "124412140710",
            "9007199254740994",
            "-0.333333333333333",
            "-124412140710",
            "-124412140710",
            "124412140710",
            "124412140710 mm",
        ];
        assert_eq!(output, format!("{}\r\n", expected.join(sep)));
    }
}

#[test]
fn template_extension_saves_template_content_type() {
    let bytes = save_bytes(&Workbook::new(), "Budget.xltx").unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut types = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("[Content_Types].xml").unwrap(), &mut types).unwrap();
    assert!(
        types.contains(r#"PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml""#),
        "{types}"
    );
}

/// Where `part`'s entry starts in the central directory of `package`.
fn central_entry(package: &[u8], part: &str) -> usize {
    let mut at = 0;
    while let Some(i) = package.get(at..).and_then(|rest| rest.windows(4).position(|w| w == b"PK\x01\x02")) {
        let entry = at + i;
        let len = u16::from_le_bytes([package[entry + 28], package[entry + 29]]) as usize;
        if &package[entry + 46..entry + 46 + len] == part.as_bytes() {
            return entry;
        }
        at = entry + 46;
    }
    panic!("{part} is not in the package");
}

/// `package` with `part` declaring `size` unpacked bytes: the reader refuses the part on the
/// declared size, so no real 512 MB part has to be built.
fn declaring(mut package: Vec<u8>, part: &str, size: u32) -> Vec<u8> {
    let at = central_entry(&package, part);
    package[at + 24..at + 28].copy_from_slice(&size.to_le_bytes());
    package
}

#[test]
fn a_part_over_the_size_limit_says_how_to_get_the_data_in() {
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().set_value(CellRef::new(0, 0), gridcraft_core::Value::text("big"));
    let package = save_bytes(&wb, "big.xlsx").unwrap();
    // The size reported in storytold/gridcraft#1242.
    let msg = open_bytes("big.xlsx", &declaring(package.clone(), "xl/worksheets/sheet1.xml", 540_278_731)).unwrap_err().to_string();
    assert!(msg.starts_with("We can't open 'big.xlsx': "), "{msg}");
    assert!(msg.contains("xl/worksheets/sheet1.xml") && msg.contains("515 MB") && msg.contains("512 MB"), "{msg}");
    assert!(msg.contains("several sheets") && msg.contains("CSV"), "{msg}");
    assert!(!msg.contains("bytes"), "{msg}");
    // Splitting sheets doesn't shrink the shared strings, which every sheet uses: only CSV helps.
    let msg = open_bytes("big.xlsx", &declaring(package.clone(), "xl/sharedStrings.xml", 540_278_731)).unwrap_err().to_string();
    assert!(msg.contains("xl/sharedStrings.xml") && msg.contains("515 MB") && msg.contains("CSV"), "{msg}");
    assert!(!msg.contains("several sheets"), "{msg}");
    // Just over the limit never reads as a size equal to it.
    let msg = open_bytes("big.xlsx", &declaring(package, "xl/worksheets/sheet1.xml", 512 * 1024 * 1024 + 1)).unwrap_err().to_string();
    assert!(msg.contains("more than 512 MB"), "{msg}");
    // A package that fails for another reason keeps its own error, oversized part or not.
    let mut broken = declaring(save_bytes(&wb, "big.xlsx").unwrap(), "xl/worksheets/sheet1.xml", 540_278_731);
    let at = central_entry(&broken, "xl/workbook.xml");
    broken[at + 46 + "xl/workbook.xml".len() - 1] = b'x';
    let msg = open_bytes("big.xlsx", &broken).unwrap_err().to_string();
    assert!(msg.starts_with("We can't open 'big.xlsx': ") && !msg.contains("unpacks"), "{msg}");
}

#[test]
fn content_wins_over_a_mismatched_extension() {
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().set_value(CellRef::new(0, 0), gridcraft_core::Value::Number(7.0));
    let package = save_bytes(&wb, "book.xlsx").unwrap();
    for name in ["book.xlsx", "book.ods", "book.xlsb", "book.csv"] {
        let (opened, _) = open_bytes(name, &package).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(opened.sheet(0).unwrap().value(CellRef::new(0, 0)), gridcraft_core::Value::Number(7.0), "{name}");
    }
    for name in ["data.xlsx", "data.csv"] {
        let (opened, _) = open_bytes(name, b"a,b\n1,2\n").unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(opened.sheet(0).unwrap().value(CellRef::new(0, 1)), gridcraft_core::Value::text("b"), "{name}");
    }
}

/// #2871: opening an XLSX reads Google Sheets' `IFERROR(__xludf.DUMMYFUNCTION("…"),cached)`
/// wrapper as the formula inside when GridCraft calculates every function it calls (including
/// the evaluator's own, such as ROW), and keeps the wrapper, and so the cached value, for a
/// Google-only function.
#[test]
fn opening_google_sheets_export_unwraps_only_formulas_gridcraft_calculates() {
    use gridcraft_core::{CellRef, Value};
    let mut wb = Workbook::new();
    let sh = std::sync::Arc::make_mut(&mut wb.sheets[0]);
    let wrapped = [
        ("A1", "IFERROR(__xludf.DUMMYFUNCTION(\"SUM(ROW(B1:B3))\"),6)", Value::Number(6.0)),
        ("A2", "IFERROR(__xludf.DUMMYFUNCTION(\"GOOGLETRANSLATE(\"\"hi\"\",\"\"en\"\",\"\"fr\"\")\"),\"salut\")", Value::text("salut")),
        ("A3", r#"IFERROR(__xludf.DUMMYFUNCTION("B1*2"),2)"#, Value::Number(2.0)),
    ];
    for (at, text, value) in &wrapped {
        let cell = gridcraft_model::Cell {
            value: value.clone(),
            formula: Some(std::sync::Arc::new(gridcraft_model::Formula::new(text))),
            ..Default::default()
        };
        sh.cells.set(CellRef::parse(at).unwrap(), cell);
    }
    let mut other = gridcraft_model::Sheet::new("Second tab");
    other.cells.set(
        CellRef::new(0, 0),
        gridcraft_model::Cell {
            value: Value::Number(3.0),
            formula: Some(std::sync::Arc::new(gridcraft_model::Formula::new(r#"IFERROR(__xludf.DUMMYFUNCTION("QUERY(B1)"),3)"#))),
            ..Default::default()
        },
    );
    wb.sheets.push(std::sync::Arc::new(other));
    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();
    let (mut opened, warnings) = open_bytes("google.xlsx", &bytes).unwrap();
    assert_eq!(warnings.iter().filter(|w| w.contains("Google Sheets")).count(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Affected cells (2 total): Sheet1!A2, 'Second tab'!A1."), "{warnings:?}");
    let text = |at: &str| opened.sheets[0].cells.get(CellRef::parse(at).unwrap()).and_then(|c| c.formula.as_ref()).map(|f| f.text.clone());
    assert_eq!(text("A1").as_deref(), Some("SUM(ROW(B1:B3))"));
    assert_eq!(text("A2").as_deref(), Some("IFERROR(__XLUDF.DUMMYFUNCTION(\"GOOGLETRANSLATE(\"\"hi\"\",\"\"en\"\",\"\"fr\"\")\"),\"salut\")"));
    assert_eq!(opened.sheets[0].cells.get(CellRef::parse("A2").unwrap()).map(|c| c.value.clone()), Some(Value::text("salut")));
    opened.sheet_mut(0).unwrap().set_value(CellRef::parse("B1").unwrap(), Value::Number(9.0));
    gridcraft_calc::Calc::new().recalc_all(&mut opened);
    assert_eq!(opened.sheets[0].value(CellRef::parse("A3").unwrap()), Value::Number(18.0));
    assert_eq!(opened.sheets[0].value(CellRef::parse("A2").unwrap()), Value::text("salut"));
}

#[test]
fn xlsx_keeps_locale_builtin_style_ids_until_a_number_format_edit() {
    use std::io::{Cursor, Read, Write};

    const STYLES: &str = "xl/styles.xml";
    const SHEET: &str = "xl/worksheets/sheet1.xml";
    let styles = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
        <numFmts count="1"><numFmt numFmtId="164" formatCode="0.000&quot; kg&quot;"/></numFmts>
        <cellXfs count="7">
            <xf numFmtId="0"/><xf numFmtId="58" applyNumberFormat="1"/>
            <xf numFmtId="27" applyNumberFormat="1"/><xf numFmtId="36" applyNumberFormat="1"/>
            <xf numFmtId="50" applyNumberFormat="1"/><xf numFmtId="14" applyNumberFormat="1"/>
            <xf numFmtId="164" applyNumberFormat="1"/>
        </cellXfs>
    </styleSheet>"#;
    let worksheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
        <sheetData><row r="1">
            <c r="A1" s="1"><f>TODAY()</f><v>46360</v></c>
            <c r="B1" s="2"><v>46361</v></c><c r="C1" s="3"><v>46362</v></c>
            <c r="D1" s="4"><v>46363</v></c><c r="E1" s="5"><v>46364</v></c>
            <c r="F1" s="6"><v>3.5</v></c>
        </row><row r="2">
            <c r="A2" s="1"><v>1</v></c><c r="B2" s="1"><v>1</v></c>
            <c r="C2" s="1"><v>1</v></c><c r="D2" s="1"><v>1</v></c>
            <c r="E2" s="1"><v>1</v></c>
        </row></sheetData>
    </worksheet>"#;
    let seed = gridcraft_xlsx::write_xlsx(&Workbook::new()).unwrap();
    let mut seed = zip::ZipArchive::new(Cursor::new(seed)).unwrap();
    let mut package = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..seed.len() {
        let mut part = seed.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        package.start_file(name.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
        match name.as_str() {
            STYLES => package.write_all(styles.as_bytes()).unwrap(),
            SHEET => package.write_all(worksheet.as_bytes()).unwrap(),
            _ => {
                std::io::copy(&mut part, &mut package).unwrap();
            }
        }
    }
    let input = package.finish().unwrap().into_inner();
    let mut session = crate::Session::new();
    session.execute("file.open", serde_json::json!({"name": "format-ids.xlsx", "base64": crate::io::base64_encode(&input)})).unwrap();

    // Follow the saved cell's style reference and check the corresponding XF, independently of model style IDs.
    let assert_saved_formats = |session: &mut crate::Session, expected: [u32; 6]| {
        let saved = session.execute("file.saveBytes", serde_json::json!({"format": "xlsx"})).unwrap();
        let bytes = crate::io::base64_decode(saved["base64"].as_str().unwrap()).unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut sheet_xml = String::new();
        archive.by_name(SHEET).unwrap().read_to_string(&mut sheet_xml).unwrap();
        let mut style_xml = String::new();
        archive.by_name(STYLES).unwrap().read_to_string(&mut style_xml).unwrap();
        let cell_formats = style_xml.split_once("<cellXfs ").unwrap().1.split_once("</cellXfs>").unwrap().0;
        for (address, id) in ["A1", "B1", "C1", "D1", "E1", "F1"].into_iter().zip(expected) {
            let tag = sheet_xml.split_once(&format!(r#"<c r="{address}""#)).unwrap().1.split_once('>').unwrap().0;
            let style = tag.split_once(r#" s=""#).map_or(0, |(_, rest)| rest.split_once('"').unwrap().0.parse::<usize>().unwrap());
            let xf = cell_formats.split("<xf ").nth(style + 1).unwrap();
            assert!(xf.starts_with(&format!(r#"numFmtId="{id}" "#)), "{address}: {xf}");
        }
        assert_eq!(style_xml.matches("<numFmt ").count(), 1, "{style_xml}");
        assert!(style_xml.contains(r#"<numFmt numFmtId="164" formatCode="0.000&quot; kg&quot;"/>"#), "{style_xml}");
        assert!(sheet_xml.contains("<f>TODAY()</f>"), "{sheet_xml}");
        saved
    };
    let _ = assert_saved_formats(&mut session, [58, 27, 36, 50, 14, 164]);

    // Edits that do not infer a number format retain the imported ID.
    session.execute("home.formatCells", serde_json::json!({"range": "A1", "style": {"font": {"bold": true}}})).unwrap();
    session.execute("cell.set", serde_json::json!({"cell": "B1", "input": "=1+2"})).unwrap();
    let _ = assert_saved_formats(&mut session, [58, 27, 36, 50, 14, 164]);

    // An unchanged number format carried in a whole style keeps its ID even when the
    // active cell has another format. Edit the full style, as a caller of cell.get can.
    session.execute("selection.set", serde_json::json!({"cell": "E1"})).unwrap();
    let mut unchanged = session.execute("cell.get", serde_json::json!({"cell": "D1"})).unwrap()["style"].clone();
    assert_eq!(unchanged["num_fmt"], "General");
    assert_eq!(unchanged["xlsx_builtin_num_fmt"], 50);
    unchanged["font"]["italic"] = serde_json::json!(true);
    session.execute("home.formatCells", serde_json::json!({"range": "D1", "style": unchanged})).unwrap();

    let mut changed = session.execute("cell.get", serde_json::json!({"cell": "A1"})).unwrap()["style"].clone();
    assert_eq!(changed["xlsx_builtin_num_fmt"], 58);
    changed["num_fmt"] = serde_json::json!("0.00");
    session.execute("home.formatCells", serde_json::json!({"range": "A1", "style": changed})).unwrap();
    let saved = assert_saved_formats(&mut session, [2, 27, 36, 50, 14, 164]);

    let mut reopened = crate::Session::new();
    reopened.execute("file.open", serde_json::json!({"name": "format-ids.xlsx", "base64": saved["base64"]})).unwrap();
    let edited = reopened.execute("cell.get", serde_json::json!({"cell": "A1"})).unwrap();
    assert_eq!(edited["style"]["num_fmt"], "0.00");
    assert!(edited["style"].get("xlsx_builtin_num_fmt").is_none());
    let kept = reopened.execute("cell.get", serde_json::json!({"cell": "D1"})).unwrap();
    assert_eq!(kept["style"]["xlsx_builtin_num_fmt"], 50);
    assert_eq!(kept["style"]["font"]["italic"], true);

    // Direct code edits can still choose General, and explicit null clears the metadata.
    session.execute("home.numberFormat", serde_json::json!({"range": "B1", "code": "0.00"})).unwrap();
    session.execute("home.formatCells", serde_json::json!({"range": "C1", "style": {"numFmt": "General"}})).unwrap();
    session.execute("home.formatCells", serde_json::json!({"range": "D1", "style": {"xlsx_builtin_num_fmt": null}})).unwrap();
    for style in [
        serde_json::json!({"num_fmt": "0.00", "xlsx_builtin_num_fmt": "58"}),
        serde_json::json!({"num_fmt": "General", "xlsx_builtin_num_fmt": 14}),
        serde_json::json!({"xlsx_builtin_num_fmt": 58}),
        serde_json::json!({"num_fmt": "0.00", "xlsx_builtin_num_fmt": 58}),
    ] {
        assert!(session.execute("home.formatCells", serde_json::json!({"range": "A1:E1", "style": style})).is_err(), "{style}");
    }
    let _ = assert_saved_formats(&mut session, [2, 2, 0, 0, 14, 164]);

    // A format inferred on entry replaces the imported ID. An ordinary number still keeps it.
    for (cell, input) in [("A2", "7/10/2026"), ("B2", "15%"), ("C2", "=DATE(2026,7,10)"), ("E2", "42")] {
        session.execute("cell.set", serde_json::json!({"cell": cell, "input": input})).unwrap();
    }
    let html = r#"<table><tr><td x:num="10000">Rp10,000.00</td></tr></table>"#;
    session.execute("edit.paste", serde_json::json!({"at": "D2", "text": "Rp10,000.00", "html": html})).unwrap();
    let saved = session.execute("file.saveBytes", serde_json::json!({"format": "xlsx"})).unwrap();
    reopened.execute("file.open", serde_json::json!({"name": "format-ids.xlsx", "base64": saved["base64"]})).unwrap();
    for (cell, code) in [("A2", "m/d/yyyy"), ("B2", "0%"), ("C2", "m/d/yyyy"), ("D2", "\"Rp\"#,##0.00")] {
        let result = reopened.execute("cell.get", serde_json::json!({"cell": cell})).unwrap();
        assert_eq!(result["style"]["num_fmt"], code, "{cell}");
        assert!(result["style"].get("xlsx_builtin_num_fmt").is_none(), "{cell}");
    }
    let html_paste = reopened.execute("cell.get", serde_json::json!({"cell": "D2"})).unwrap();
    assert_eq!(html_paste["value"], 10000.0);
    let ordinary = reopened.execute("cell.get", serde_json::json!({"cell": "E2"})).unwrap();
    assert_eq!(ordinary["style"]["xlsx_builtin_num_fmt"], 58);
}

#[test]
fn a_web_page_saved_as_xls_opens_its_table() {
    // #3166: a web app's "Export to Excel" is an HTML table saved as .xls; it opened as lines of
    // markup. Excel opens the table: values read as typed, <th> bold and centred, <x:Name> names
    // the sheet.
    let page = "\u{feff}<html xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><head><meta charset=\"UTF-8\">\
        <!--[if gte mso 9]><xml><x:ExcelWorksheets><x:ExcelWorksheet><x:Name>Orders</x:Name></x:ExcelWorksheet></x:ExcelWorksheets></xml><![endif]-->\
        </head><body><table><thead><tr><th>Item</th><th>Qty</th><th>Code</th></tr></thead><tbody>\
        <tr><td>Kiwi &amp;\n Lime</td><td>12</td><td>007</td></tr><tr><td>Plum</td><td x:num=\"4.5\">4,50</td><td>042</td></tr>\
        </tbody></table></body></html>";
    let (wb, warnings) = open_bytes("orders.xls", page.as_bytes()).unwrap();
    assert!(warnings.first().is_some_and(|w| w.contains("is a web page (HTML)")), "{warnings:?}");
    let sh = wb.sheet(0).unwrap();
    assert_eq!(sh.name, "Orders");
    let v = |a: &str| sh.value(CellRef::parse(a).unwrap());
    assert_eq!(v("A1"), gridcraft_core::Value::text("Item"));
    assert_eq!(v("A2"), gridcraft_core::Value::text("Kiwi & Lime"));
    assert_eq!(v("B2"), gridcraft_core::Value::number(12.0));
    assert_eq!(v("C2"), gridcraft_core::Value::number(7.0), "read like typed input, as Excel does");
    assert_eq!(v("B3"), gridcraft_core::Value::number(4.5), "the number the page recorded");
    let style = |a: &str| wb.styles.get(sh.style_id(CellRef::parse(a).unwrap())).clone();
    assert!(style("A1").font.bold && style("A1").align.h == gridcraft_model::HAlign::Center);
    assert!(!style("A2").font.bold);
    // Opened as text, codes keep their zeros; a page named .html gets no warning.
    let (wb, warnings) = open_bytes_with("orders.html", page.as_bytes(), None, true).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(wb.sheet(0).unwrap().value(CellRef::parse("C2").unwrap()), gridcraft_core::Value::text("007"));
    // Plain text that merely starts with a tag-like word is still read as CSV.
    let (wb, _) = open_bytes("notes.csv", b"<b>,1\nx,2\n").unwrap();
    assert_eq!(wb.sheet(0).unwrap().value(CellRef::parse("B2").unwrap()), gridcraft_core::Value::number(2.0));
}

#[test]
fn a_web_page_table_keeps_its_characters_text_and_header_formats() {
    // A page saved in Windows-1252 keeps its accented letters (it read as replacement characters).
    let mut page = b"<html><body><table><tr><th>Caf".to_vec();
    page.push(0xE9);
    page.extend_from_slice(b"</th><th>2024-01-15</th></tr><tr><td>Plum</td><td x:num=\"4.5\">4,50</td></tr></table></body></html>");
    let (wb, _) = open_bytes("menu.xls", &page).unwrap();
    let sh = wb.sheet(0).unwrap();
    assert_eq!(sh.value(CellRef::parse("A1").unwrap()), gridcraft_core::Value::text("Café"));
    // A date in a header cell stays a date, bold and centred (its format was replaced).
    let b1 = wb.styles.get(sh.style_id(CellRef::parse("B1").unwrap()));
    assert!(matches!(sh.value(CellRef::parse("B1").unwrap()), gridcraft_core::Value::Number(_)));
    assert!(b1.font.bold && b1.align.h == gridcraft_model::HAlign::Center);
    assert_ne!(b1.num_fmt.as_str(), "General", "the date keeps its date format");
    assert_eq!(sh.value(CellRef::parse("B2").unwrap()), gridcraft_core::Value::number(4.5));
    // Opened as text, a cell keeps the text it shows, not the number the page recorded for it.
    let (wb, _) = open_bytes_with("menu.xls", &page, None, true).unwrap();
    assert_eq!(wb.sheet(0).unwrap().value(CellRef::parse("B2").unwrap()), gridcraft_core::Value::text("4,50"));
}

#[test]
fn a_web_page_table_uses_the_declared_charset() {
    for (declaration, bytes, expected) in [
        (
            r#"<meta http-equiv="Content-Type" content="text/html; charset=Shift_JIS">"#,
            b"\x93\xfa\x96\x7b\x8c\xea\x82\xcc\x95\x5c".as_slice(),
            "日本語の表",
        ),
        (r#"<meta charset="windows-1250">"#, b"P\xf8\xedli\x9a".as_slice(), "Příliš"),
        (r#"<!-- charset=windows-1252 --><meta charset="windows-1250">"#, b"P\xf8\xedli\x9a".as_slice(), "Příliš"),
        (r#"<meta charset="utf-8">"#, b"caf\xe9".as_slice(), "caf\u{e9}"),
    ] {
        let mut page = format!("<html><head>{declaration}</head><body><table><tr><td>").into_bytes();
        page.extend_from_slice(bytes);
        page.extend_from_slice(b"</td><td>sentinel</td></tr></table></body></html>");
        let (book, _) = open_bytes("table.htm", &page).unwrap();
        let sheet = book.sheet(0).unwrap();
        assert_eq!(sheet.value(CellRef::new(0, 0)), gridcraft_core::Value::text(expected));
        assert_eq!(sheet.value(CellRef::new(0, 1)), gridcraft_core::Value::text("sentinel"));
    }
}

#[test]
fn a_web_page_table_bom_overrides_a_conflicting_declaration() {
    let page = "\u{feff}<html><head><meta charset=\"windows-1252\"></head><body><table><tr><td>caf\u{e9}</td></tr></table></body></html>";
    let (book, _) = open_bytes("table.htm", page.as_bytes()).unwrap();
    assert_eq!(book.sheet(0).unwrap().value(CellRef::new(0, 0)), gridcraft_core::Value::text("caf\u{e9}"));
}

#[test]
fn a_web_page_table_opens_after_a_leading_comment_and_keeps_nonbreaking_spaces() {
    // An exporter's comment before <html> still makes a web page; `&nbsp;` stays a non-breaking
    // space, as Excel keeps it, while ordinary whitespace collapses.
    let page = "<!-- exported by a web app -->\n<html><body><table><tr><td>New&nbsp;&nbsp;York</td><td>a \n b</td></tr></table></body></html>";
    let (wb, warnings) = open_bytes("cities.xls", page.as_bytes()).unwrap();
    assert!(warnings.first().is_some_and(|w| w.contains("is a web page (HTML)")), "{warnings:?}");
    let sh = wb.sheet(0).unwrap();
    assert_eq!(sh.value(CellRef::parse("A1").unwrap()), gridcraft_core::Value::text("New\u{a0}\u{a0}York"));
    assert_eq!(sh.value(CellRef::parse("B1").unwrap()), gridcraft_core::Value::text("a b"));
}

#[test]
fn html_import_preserves_outer_cells_and_rows_after_nested_table() {
    let page = "<!doctype html>\n<table>\n  <tr><td>Start</td><td>11</td></tr>\n  <tr><td>Container<table><tr><td>Inner</td></tr></table></td><td>22</td></tr>\n  <tr><td>After inner table</td><td>33</td></tr>\n</table>";
    let (wb, warnings) = open_bytes("nested.html", page.as_bytes()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let sh = wb.sheet(0).unwrap();
    let v = |a: &str| sh.value(CellRef::parse(a).unwrap());
    assert_eq!(v("A1"), gridcraft_core::Value::text("Start"));
    assert_eq!(v("B1"), gridcraft_core::Value::number(11.0));
    assert_eq!(v("A2"), gridcraft_core::Value::text("Container"));
    assert_eq!(v("B2"), gridcraft_core::Value::number(22.0));
    assert_eq!(v("A3"), gridcraft_core::Value::text("Inner"));
    assert_eq!(v("A4"), gridcraft_core::Value::text("After inner table"));
    assert_eq!(v("B4"), gridcraft_core::Value::number(33.0));
}

/// A small SYLK file written the way spreadsheets export one: a header, number formats, column
/// widths, cells that carry on from the last row or column, formulas in R1C1 and a shared formula.
const SYLK: &str = "ID;PTEST;N;E\r\nP;PGeneral\r\nP;P0.00\r\nP;Pyyyy\\-mm\\-dd\r\nF;W1 1 18\r\nF;W2 3 9\r\nB;Y5;X7\r\n\
C;Y1;X1;K\"Item\"\r\nC;X2;K\"Qty\"\r\nC;X4;K\"Total\"\r\n\
C;Y2;X1;K\"Bolts;; small\"\r\nC;X2;K12\r\nF;P1;F$2G;X3\r\nC;X3;K0.35\r\nC;X4;K4.2;ERC[-2]*RC[-1]\r\n\
C;X5;K52;ER2C2+R[1]C[-3]\r\nC;X6;KTRUE\r\nC;X7;K8.4;ERC[-3]*2\r\n\
C;Y3;X1;K\"Nuts \"\"hex\"\"\"\r\nC;X2;K40\r\nC;X3;K0.12\r\nC;X4;K4.8;ERC[-2]*RC[-1]\r\nC;X5;K\"big\";EIF(R4C4>5,\"big\",\"small\")\r\nC;X7;K9.6;S;R2;C7\r\n\
C;Y4;X1;K\"Sum\"\r\nC;X4;K9;ESUM(R[-2]C:R[-1]C)\r\nC;X5;K#DIV/0!;E1/0\r\nC;X7;K18;ESUM(C4)\r\n\
F;P2;FG0G;Y5;X2\r\nC;Y5;X2;K45000\r\nC;X3;K\"R2C3\";E\"R2C3\"\r\nE\r\n";

#[test]
fn sylk_files_open_with_values_formulas_formats_and_widths() {
    let (wb, warnings) = open_bytes("Parts list.slk", SYLK.as_bytes()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let sh = wb.sheet(0).unwrap();
    assert_eq!(sh.name, "Parts list", "the sheet is named after the file");
    let at = |a: &str| CellRef::parse(a).unwrap();
    let formula = |a: &str| sh.cell(at(a)).and_then(|c| c.formula.as_ref()).map(|f| f.text.clone());
    let text = |s: &str| gridcraft_core::Value::Text(s.into());
    assert_eq!(sh.value(at("A1")), text("Item"));
    assert_eq!(sh.value(at("A2")), text("Bolts; small"), ";; is a semicolon");
    assert_eq!(sh.value(at("A3")), text("Nuts \"\"hex\"\""), "text is kept between the outer quotes as written");
    assert_eq!(sh.value(at("B2")), gridcraft_core::Value::Number(12.0));
    assert_eq!(sh.value(at("F2")), gridcraft_core::Value::Bool(true));
    assert_eq!(sh.value(at("E4")), gridcraft_core::Value::Error(gridcraft_core::CellError::Div0));
    assert_eq!(sh.value(at("D4")), gridcraft_core::Value::Number(9.0), "a formula keeps the value the file cached");
    assert_eq!(formula("D2").as_deref(), Some("B2*C2"));
    assert_eq!(formula("E2").as_deref(), Some("$B$2+B3"));
    assert_eq!(formula("E3").as_deref(), Some("IF($D$4>5,\"big\",\"small\")"));
    assert_eq!(formula("D4").as_deref(), Some("SUM(D2:D3)"));
    assert_eq!(formula("G3").as_deref(), Some("D3*2"), "a shared formula is the other cell's, moved");
    assert_eq!(formula("G4").as_deref(), Some("SUM($D:$D)"), "C4 alone is the whole column");
    assert_eq!(formula("C5").as_deref(), Some("\"R2C3\""), "text in quotes isn't a reference");
    // `F;P1;X3` formats the cell on the current row only.
    let fmt = |a: &str| wb.styles.get(sh.style_id(at(a))).num_fmt.as_str().to_string();
    assert_eq!(fmt("C2"), "0.00");
    assert_eq!(fmt("C3"), "General");
    assert_eq!(fmt("B5"), "yyyy\\-mm\\-dd");
    // Widths are in characters, like the Column Width dialog's.
    let chars = |c: u32| gridcraft_model::points_to_chars(f64::from(sh.col_width(c)));
    assert_eq!((chars(0), chars(1), chars(2)), (18.0, 9.0, 9.0));
    assert_eq!(sh.cols.get(&3).and_then(|i| i.size), None, "column D keeps the default width");
}

#[test]
fn sylk_r1c1_formulas_become_a1() {
    let b2 = CellRef::parse("B2").unwrap();
    for (r1c1, a1) in [
        ("RC", "B2"),
        ("R[1]C[-1]", "A3"),
        ("R1C1:R2C2", "$A$1:$B$2"),
        ("R3", "$3:$3"),
        ("R1:R[2]", "$1:4"),
        ("C[1]", "C:C"),
        ("SUM(C3:C4)", "SUM($C:$D)"),
        ("ROUND(RC[1],2)+RATE(1,2,3)", "ROUND(C2,2)+RATE(1,2,3)"),
        ("'R1C1 sheet'!R1C1", "'R1C1 sheet'!$A$1"),
        ("Sheet2!RC", "Sheet2!B2"),
        ("R2D2+rc", "R2D2+B2"),
        ("R[-5]C", "#REF!"),
        ("\"RC\"&R1C1", "\"RC\"&$A$1"),
    ] {
        assert_eq!(craft_csv::sylk::r1c1_formula_to_a1(r1c1, (b2.row, b2.col)), a1, "{r1c1}");
    }
}

#[test]
fn sylk_rejects_other_files_and_survives_damage() {
    assert!(open_bytes("not.slk", b"A,B\n1,2\n").is_err(), "a SYLK file starts with ID");
    // Positions off the sheet, broken numbers, a missing end and a format past the list.
    let (wb, warnings) =
        open_bytes("damaged.slk", b"ID;P\nC;Y0;X1;K1\nC;Y2;X99999;K2\nC;Y3;X1;K1e999\nF;P7;Y3;X1\nF;W5 2 9\nC;Y4;X1;K5;E(((\n").unwrap();
    let sh = wb.sheet(0).unwrap();
    assert_eq!(sh.cells.iter().count(), 2, "{:?}", sh.cells.iter().collect::<Vec<_>>());
    assert_eq!(sh.value(CellRef::parse("A3").unwrap()), gridcraft_core::Value::Text("1e999".into()));
    assert_eq!(warnings.len(), 1, "skipped records are reported: {warnings:?}");
}

/// #4360: Excel marks a SYLK file written with the 1904 date system in the options record's `V`
/// field (`V4`; `V0` is the 1900 system). Reading that field keeps the dates the file shows, and
/// saving as XLSX keeps the calendar, instead of moving every date back 1,462 days.
#[test]
fn sylk_options_record_keeps_the_1904_calendar() {
    // A1 is 2020-02-29 12:00 in the 1904 system; B1 is a plain number beside it.
    let text = b"ID;P\r\nO;L;D;V4;K47;G100 0.001\r\nB;Y1;X5\r\nP;Pyyyy\\-mm\\-dd hh:mm\r\nF;P0;Y1;X1\r\n\
C;Y1;X1;K42428.5\r\nC;X2;K17.5\r\nC;X3;EYEAR(RC[-2])\r\nC;X4;EMONTH(RC[-3])\r\nC;X5;EDAY(RC[-4])\r\nE\r\n";
    let (mut wb, warnings) = open_bytes("1904.slk", text).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(wb.date_system, gridcraft_core::DateSystem::D1904);
    gridcraft_calc::Calc::new().recalc_all(&mut wb);
    let sh = wb.sheet(0).unwrap();
    let at = |a: &str| CellRef::parse(a).unwrap();
    assert_eq!(sh.value(at("A1")), gridcraft_core::Value::Number(42428.5), "the serial is kept");
    let fmt = wb.styles.get(sh.style_id(at("A1"))).num_fmt.as_str().to_string();
    assert_eq!(crate::display::format(&sh.value(at("A1")), &fmt, &wb).text, "2020-02-29 12:00");
    assert_eq!(sh.value(at("C1")), gridcraft_core::Value::Number(2020.0));
    assert_eq!(sh.value(at("D1")), gridcraft_core::Value::Number(2.0));
    assert_eq!(sh.value(at("E1")), gridcraft_core::Value::Number(29.0));
    // Saving as XLSX keeps the calendar, so Excel reopens the represented date.
    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();
    let (back, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    assert_eq!(back.date_system, gridcraft_core::DateSystem::D1904);

    // A UTF-8 BOM before the ID record doesn't hide the option.
    let mut bom = b"\xEF\xBB\xBF".to_vec();
    bom.extend_from_slice(text);
    let (wb, _) = open_bytes("bom.slk", &bom).unwrap();
    assert_eq!(wb.date_system, gridcraft_core::DateSystem::D1904);

    // The 1900 control record (`V0`) keeps the default calendar.
    let text_1900 = String::from_utf8_lossy(text).replace("V4", "V0");
    let (wb, _) = open_bytes("1900.slk", text_1900.as_bytes()).unwrap();
    assert_eq!(wb.date_system, gridcraft_core::DateSystem::D1900);
}

#[test]
fn sylk_survives_huge_relative_offsets_and_width_floods() {
    // Relative offsets at the edge of i64 fall off the sheet instead of overflowing.
    let text = b"ID;P\nC;Y1;X1;K0;ER[9223372036854775807]C\nC;Y2;X1;K0;ER[-9223372036854775808]C[-9223372036854775808]\nE\n";
    assert!(open_bytes("offsets.slk", text).is_ok());
    // Width records over every column, many times over: the import keeps a bounded number.
    let mut flood = b"ID;P\n".to_vec();
    for _ in 0..5000 {
        flood.extend_from_slice(b"F;W1 16384 12\n");
    }
    flood.extend_from_slice(b"C;Y1;X1;K1\nE\n");
    let (wb, _) = open_bytes("widths.slk", &flood).unwrap();
    assert_eq!(wb.sheet(0).unwrap().value(CellRef::parse("A1").unwrap()), gridcraft_core::Value::Number(1.0));
}

/// A FIFO with no writer would block an open forever: it is refused before it is opened.
#[cfg(unix)]
#[test]
fn reading_a_fifo_is_refused_without_blocking() {
    let dir = std::env::temp_dir().join(format!("gridcraft-fifo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fifo = dir.join("pipe.xlsx");
    if !std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success()) {
        let _ = std::fs::remove_dir_all(&dir);
        return; // no mkfifo here
    }
    let err = read_file(fifo.to_str().unwrap()).unwrap_err().to_string();
    assert!(err.contains("only regular files"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Merges far from what is copied or exported, in a hostile number, are indexed once instead of
/// being scanned for every cell; a merge running past the table is clipped to it.
#[test]
fn html_merge_lookups_and_spans_stay_bounded() {
    let mut wb = book_with_picture("A1", (0, 0));
    let sh = wb.sheet_mut(0).unwrap();
    for i in 0..200_000u32 {
        sh.merges.push(RangeRef::new(CellRef::new(500_000 + i * 2, 5), CellRef::new(500_000 + i * 2, 6)));
    }
    sh.merges.push(RangeRef::new(CellRef::new(0, 0), CellRef::new(gridcraft_core::MAX_ROWS - 1, 1)));
    sh.set_value(CellRef::new(2, 1), gridcraft_core::Value::Number(2.0));
    let html = copied(&wb, "A1:C50");
    assert!(html.contains("rowspan=\"50\" colspan=\"2\""), "{html}");
    let page = to_html(&wb, 0).unwrap();
    // The table is A1:B3 (the used range): the whole-height merge spans its three rows only.
    assert!(page.contains("rowspan=\"3\" colspan=\"2\""), "{page}");
    // Merges stacked over one another past a few per cell are refused, not walked.
    let sh = wb.sheet_mut(0).unwrap();
    sh.merges = vec![RangeRef::new(CellRef::new(0, 0), CellRef::new(2, 1)); 100];
    assert!(to_html(&wb, 0).is_err());
    assert!(range_html(&wb, 0, RangeRef::parse("A1:B3").unwrap(), "").is_none());
}

/// Thousands of pictures over thousands of custom rows: each is placed through a row index.
#[test]
fn html_export_places_many_pictures_over_many_custom_rows() {
    let mut wb = book_with_picture("A1", (0, 0));
    let sh = wb.sheet_mut(0).unwrap();
    for row in 0..50_000 {
        sh.rows.insert(row, gridcraft_model::LineInfo { size: Some(30.0), ..Default::default() });
    }
    let image = sh.images[0].clone();
    for i in 0..5_000u32 {
        let mut im = image.clone();
        im.anchor.cell = CellRef::new(40_000 + i, 0);
        sh.images.push(im);
    }
    let page = to_html(&wb, 0).unwrap();
    assert!(page.contains(&format!("top:{}px", 30 * 44_999)), "last picture placed by the index");
}

/// One long text shown by many cells: the page fails at its byte limit instead of growing on.
#[test]
fn html_export_refuses_a_page_past_its_byte_limit() {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    let text = gridcraft_core::Value::text("x".repeat(32_000));
    for row in 0..10_000 {
        sh.set_value(CellRef::new(row, 0), text.clone());
    }
    let err = to_html(&wb, 0).unwrap_err();
    assert!(err.to_string().contains("MiB"), "{err}");
}

#[test]
fn escaping_stops_at_the_room_left() {
    assert_eq!(esc_within("a&b<c>\"d", 100).as_deref(), Some(esc("a&b<c>\"d").as_str()));
    assert_eq!(esc_within("&&&", 14), None, "three `&amp;` are 15 bytes");
    assert_eq!(esc_within("&&&", 15).as_deref(), Some("&amp;&amp;&amp;"));
}

#[test]
fn the_merge_index_holds_a_bounded_number_of_cells() {
    let mut sh = Sheet::new("S");
    let rect = RangeRef::new(CellRef::new(0, 0), CellRef::new(1_100_000, 0));
    sh.merges.push(RangeRef::new(CellRef::new(0, 0), CellRef::new(999_999, 0)));
    assert_eq!(merge_index(&sh, rect).map(|m| m.len()), Some(1_000_000));
    sh.merges = vec![RangeRef::new(CellRef::new(0, 0), CellRef::new(1_000_000, 0))];
    assert!(merge_index(&sh, rect).is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn desktop_save_rejects_file_names_spelled_as_directories() {
    let fixture = save_fixture("trailing-separator");
    let file = fixture.path().join("book.xlsx");
    std::fs::write(&file, b"original").unwrap();
    for suffix in ["", ".", ".."] {
        let spelling = format!("{}{}{suffix}", file.display(), std::path::MAIN_SEPARATOR);
        assert!(crate::file_access::unconfined(|| write_file(&spelling, b"new")).is_err());
    }
    assert_eq!(std::fs::read(file).unwrap(), b"original");
}

#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn desktop_save_replaces_a_valid_relative_symlink_and_keeps_the_target_mode() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = save_fixture("desktop-alias");
    let parent = fixture.path().join("sub");
    std::fs::create_dir(&parent).unwrap();
    let target = fixture.path().join("original.xlsx");
    std::fs::write(&target, b"original").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    let alias = parent.join("book.xlsx");
    std::os::unix::fs::symlink("../original.xlsx", &alias).unwrap();
    crate::file_access::unconfined(|| write_file(alias.to_str().unwrap(), b"new")).unwrap();
    assert!(std::fs::symlink_metadata(&alias).unwrap().is_file());
    assert_eq!(std::fs::read(&alias).unwrap(), b"new");
    assert_eq!(std::fs::metadata(alias).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::read(target).unwrap(), b"original");
}

/// A target inside the write root can still be outside a narrower retained parent handle.
/// Metadata refusal must not replace its symlink with a more widely readable saved copy.
#[cfg(all(not(target_arch = "wasm32"), unix))]
#[test]
fn failed_destination_metadata_does_not_widen_a_saved_copy() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = save_fixture("metadata-refused");
    let selected = fixture.path().join("selected");
    std::fs::create_dir_all(selected.join("sub")).unwrap();
    let private = selected.join("private.xlsx");
    std::fs::write(&private, b"private sentinel").unwrap();
    std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o600)).unwrap();
    let alias = selected.join("sub/book.xlsx");
    std::os::unix::fs::symlink("../private.xlsx", &alias).unwrap();
    let roots = crate::file_access::AutomationRoots::new(None, Some(&selected)).unwrap();
    let result = crate::file_access::confine(roots.as_ref(), || write_file(alias.to_str().unwrap(), b"new saved copy"));
    assert!(result.is_err(), "a refused metadata lookup cannot be treated as a new file");
    assert!(std::fs::symlink_metadata(&alias).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read(&private).unwrap(), b"private sentinel");
    assert_eq!(std::fs::metadata(&private).unwrap().permissions().mode() & 0o777, 0o600);
    // Also refuse a leaf whose target disappeared after an earlier path check.
    let dangling = selected.join("sub/lost.xlsx");
    std::os::unix::fs::symlink("missing.xlsx", &dangling).unwrap();
    let dir = cap_std::fs::Dir::open_ambient_dir(selected.join("sub"), cap_std::ambient_authority()).unwrap();
    assert!(atomic_write(&dir, std::ffi::OsStr::new("lost.xlsx"), b"new saved copy", dir.metadata("lost.xlsx")).is_err());
    assert!(std::fs::symlink_metadata(dangling).unwrap().file_type().is_symlink());
}

#[test]
fn json_import_normalizes_iteration_settings_and_warns_about_changes() -> std::result::Result<(), Box<dyn std::error::Error>> {
    // A synthetic blank workbook exercises the import without evaluating any formulas.
    let mut json = serde_json::to_value(Workbook::new())?;
    let max = CalcSettings::MAX_ITERATIONS;
    let cases = [(0, -0.5, 1, 0.5), (max + 1, 0.25, max, 0.25), (u32::MAX, 0.5, max, 0.5), (1, 0.0, 1, 0.0), (max, 0.25, max, 0.25)];
    for name in ["book.json", "book.scjson"] {
        for (iterations, change, expected_iterations, expected_change) in cases {
            json["calc"]["max_iterations"] = serde_json::json!(iterations);
            json["calc"]["max_change"] = serde_json::json!(change);
            let (wb, warnings) = open_bytes(name, &serde_json::to_vec(&json)?)?;

            assert_eq!(wb.calc.max_iterations, expected_iterations);
            assert_eq!(wb.calc.max_change, expected_change);
            assert_eq!(warnings.len(), usize::from(iterations != expected_iterations) + usize::from(change != expected_change));
            if iterations != expected_iterations {
                let detail = format!("Maximum Iterations changed from {iterations} to {expected_iterations}");
                assert!(warnings.iter().any(|warning| warning.contains(&detail)), "{warnings:?}");
            }
            if change != expected_change {
                let detail = format!("Maximum Change changed from {change} to {expected_change}");
                assert!(warnings.iter().any(|warning| warning.contains(&detail)), "{warnings:?}");
            }
        }
    }
    Ok(())
}

#[test]
fn json_import_rejects_mistyped_iteration_settings() -> std::result::Result<(), Box<dyn std::error::Error>> {
    for name in ["book.json", "book.scjson"] {
        for (field, wrong_value) in [("max_iterations", "100"), ("max_change", "0.001")] {
            let mut json = serde_json::to_value(Workbook::new())?;
            json["calc"][field] = serde_json::json!(wrong_value);
            let Err(EngineError::Other(message)) = open_bytes(name, &serde_json::to_vec(&json)?) else {
                panic!("{name} accepted or misreported a string for {field}");
            };
            assert!(message.contains("invalid type"), "{message}");
        }
    }
    Ok(())
}

#[test]
fn json_without_sheets_keeps_its_text_defaults() -> std::result::Result<(), Box<dyn std::error::Error>> {
    // Saved and opened as GridCraft JSON, with the sheet list emptied in between: the reset to a
    // new workbook carries the text defaults across with the macros.
    let mut saved = Workbook::new();
    saved.text_defaults.asian = gridcraft_model::ScriptDefault {
        language: Some("ja".into()),
        country: Some("JP".into()),
        font: Some("Noto Sans CJK JP".into()),
        ..Default::default()
    };
    saved.macros.push(gridcraft_model::Macro { name: "Totals".into(), ..Default::default() });
    let mut v: serde_json::Value = serde_json::from_slice(&save_bytes(&saved, "book.json")?)?;
    v["sheets"] = serde_json::json!([]);
    let (wb, warnings) = open_bytes("book.json", v.to_string().as_bytes())?;
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(!wb.sheets.is_empty(), "a workbook without sheets opens as a new one");
    assert_eq!(wb.text_defaults, saved.text_defaults);
    assert_eq!(wb.macros, saved.macros);
    Ok(())
}

#[test]
fn text_named_xlsx_opens_with_a_warning_but_real_csv_does_not() {
    // #3975: a ".xlsx" that isn't a ZIP package was read as a one-cell text file without a word.
    let (wb, warnings) = open_bytes("broken.xlsx", b"kein zip\n").unwrap();
    assert_eq!(wb.sheets.len(), 1);
    assert!(warnings.iter().any(|w| w.contains("broken.xlsx") && w.contains("isn't a valid .xlsx package")), "{warnings:?}");
    // Text under an honest name opens as before, with no warning.
    let (_, warnings) = open_bytes("book.csv", b"a,b\n1,2\n").unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// Where a browser's table layout puts each cell: the table row and column it starts at and its
/// text, with a merged cell's other slots marked as taken.
fn table_slots(html: &str) -> Vec<(usize, usize, String)> {
    let body = html.split("<table").nth(1).and_then(|t| t.split("</table>").next()).unwrap();
    let mut taken: Vec<Vec<bool>> = Vec::new();
    let mut slots = Vec::new();
    for (row, tr) in body.split("<tr").skip(1).enumerate() {
        while taken.len() <= row {
            taken.push(Vec::new());
        }
        let mut col = 0;
        for cell in tr.split("<td").skip(1) {
            let attrs = cell.split('>').next().unwrap_or_default();
            let span = |name: &str| -> usize {
                attrs.split(&format!(" {name}=\"")).nth(1).and_then(|s| s.split('"').next()).and_then(|s| s.parse().ok()).unwrap_or(1)
            };
            let (rowspan, colspan) = (span("rowspan"), span("colspan"));
            let text = cell.split_once('>').map_or("", |(_, rest)| rest.split("</td>").next().unwrap_or_default()).to_string();
            while taken.get(row).and_then(|r| r.get(col)).copied().unwrap_or(false) {
                col += 1;
            }
            slots.push((row, col, text));
            for r in row..row + rowspan {
                while taken.len() <= r {
                    taken.push(Vec::new());
                }
                for c in col..col + colspan {
                    if taken[r].len() <= c {
                        taken[r].resize(c + 1, false);
                    }
                    taken[r][c] = true;
                }
            }
            col += colspan;
        }
    }
    slots
}

/// #4356: a merge spans the rows the table keeps, so the cells after it stay in their columns.
#[test]
fn html_export_spans_a_merge_over_the_rows_the_table_keeps() {
    let book = |hidden_row: bool| {
        let mut wb = Workbook::new();
        let sh = wb.sheet_mut(0).unwrap();
        sh.set_value(CellRef::new(0, 0), gridcraft_core::Value::text("label"));
        for row in 0..3 {
            sh.set_value(CellRef::new(row, 1), gridcraft_core::Value::Number(f64::from(row + 1)));
        }
        sh.set_value(CellRef::new(3, 0), gridcraft_core::Value::text("AFTER_A"));
        sh.set_value(CellRef::new(3, 1), gridcraft_core::Value::text("AFTER_B"));
        sh.merges.push(RangeRef::parse("A1:A3").unwrap());
        if hidden_row {
            sh.rows.insert(1, gridcraft_model::LineInfo { hidden: true, ..Default::default() });
        }
        wb
    };
    let after = |row: usize| [(row, 0, "AFTER_A".to_string()), (row, 1, "AFTER_B".to_string())];

    // Row 2 hidden: the merge spans rows 1 and 3 of the sheet, the two rows the table keeps.
    let mut hidden = table_slots(&to_html(&book(true), 0).unwrap());
    assert_eq!(hidden.split_off(3), after(2), "{hidden:?}");
    assert_eq!(hidden, [(0, 0, "label".to_string()), (0, 1, "1".to_string()), (1, 1, "3".to_string())]);

    // A sheet with a picture takes the fixed-layout export, which already counted visible rows.
    let mut wb = book(true);
    wb.sheet_mut(0).unwrap().images.push(gridcraft_model::Image {
        id: 1,
        anchor: gridcraft_model::Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 10.0, height: 10.0, mode: Default::default() },
        data: vec![1].into(),
        mime: "image/png".into(),
        alt: String::new(),
    });
    let mut fixed = table_slots(&to_html(&wb, 0).unwrap());
    assert_eq!(fixed.split_off(3), after(2), "{fixed:?}");

    // Shown rows keep their three-row merge and their sentinels on the fourth row.
    let mut shown = table_slots(&to_html(&book(false), 0).unwrap());
    assert_eq!(shown.split_off(4), after(3), "{shown:?}");
    assert_eq!(shown.len(), 4, "A1:B4 as a browser lays it out: {shown:?}");
}
