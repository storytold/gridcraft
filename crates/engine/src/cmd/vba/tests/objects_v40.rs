use super::*;
fn params(p: &str, v: Option<Json>) -> Json {
    let mut o = json!({"property":p});
    if let Some(v) = v {
        o["value"] = v;
    }
    json!([o])
}
#[test]
fn v40_palette_and_pagesetup_reject_bad_values_before_mutation() {
    let mut s = session();
    let before = s.doc().unwrap().wb.clone();
    for a in [json!([{"index":0,"value":1}]), json!([{"index":57}]), json!([{"value":[1,2]}]), json!([{"index":1,"value":-1}])] {
        assert!(palette::call(&mut s, &a).is_err());
    }
    for (p, v) in [
        ("orientation", json!(3)),
        ("zoom", json!(401)),
        ("leftmargin", json!(-1)),
        ("fittopageswide", json!(32768)),
        ("leftheader", json!("a".repeat(256))),
        ("papersize", json!(999)),
    ] {
        assert!(printing::page_setup(&mut s, 0, &params(p, Some(v))).is_err(), "{p}");
    }
    assert!(Arc::ptr_eq(&before, &s.doc().unwrap().wb));
    palette::call(&mut s, &json!([{"index":5,"value":0x563412}])).unwrap();
    assert_eq!(s.doc().unwrap().wb.theme.indexed_color(12), Some(0x123456));
}
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn v40_print_queue_commits_only_on_success_and_keeps_a_snapshot() {
    let mut s = session();
    assert!(printing::print(&mut s, Target::Sheet(0), &json!([{}])).is_err());
    s.vba.print_available = true;
    s.vba.preview_available = true;
    s.execute("cell.set", json!({"cell":"A1","input":"original"})).unwrap();
    printing::page_setup(&mut s, 0, &params("printarea", Some(json!("A1:B3")))).unwrap();
    let uid = s.doc().unwrap().uid;
    printing::print(&mut s, Target::Sheet(0), &json!([{}])).unwrap();
    workbook::complete(&mut s, uid, false).unwrap();
    assert!(s.ui_requests.is_empty());
    printing::print(&mut s, Target::Sheet(0), &json!([{"preview":true,"copies":2}])).unwrap();
    s.execute("cell.set", json!({"cell":"A1","input":"later"})).unwrap();
    workbook::complete(&mut s, uid, true).unwrap();
    let crate::UiRequest::VbaPrint(job) = s.ui_requests.pop().unwrap() else { panic!("missing print snapshot") };
    assert!(job.bytes.starts_with(b"%PDF-"));
    assert_eq!(job.pages, 1);
    assert_eq!(job.copies, 2);
    assert_eq!(job.workbook.active().unwrap().value(CellRef::new(0, 0)), Value::text("original"));
    assert_eq!(job.preview_info()["pageList"][0]["range"], "A1:B3");
}
fn live_v40_palette_print_and_pagesetup_persist_and_failed_macro_does_not_write_pdf() {
    let root = std::env::temp_dir().join(format!("gridcraft-objects40-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let pdf = root.join("out.pdf");
    let file = root.join("book.xlsm");
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    let source =
        include_str!("../../../../../../examples/vba/objects_v40/ObjectsDemo.bas").replace("GRIDCRAFT_OBJECTS_PDF_PATH", &pdf.to_string_lossy());
    s.execute("vba.saveModule", json!({"name":"Objects40","source":source})).unwrap();
    s.execute("vba.files", json!({"path":pdf,"writable":true,"create":true})).unwrap();
    for name in ["Setup", "Again"] {
        s.execute("vba.run", json!({"name":format!("Objects40.{name}")})).unwrap();
    }
    for at in ["B1", "B2", "B3", "B7"] {
        assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(at).unwrap()), Value::Number(0x5a5046 as f64), "{at}");
    }
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("C1").unwrap()), Value::Number(9.));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("C2").unwrap()), Value::Number(5.));
    s.execute("vba.run", json!({"name":"Objects40.Pdf"})).unwrap();
    assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF-"));
    std::fs::write(&pdf, b"unchanged").unwrap();
    assert!(s.execute("vba.run", json!({"name":"Objects40.FailedPrint"})).is_err());
    assert_eq!(std::fs::read(&pdf).unwrap(), b"unchanged");
    s.execute("file.saveAs", json!({"path":file})).unwrap();
    let mut reopened = session();
    reopened.execute("file.open", json!({"path":file})).unwrap();
    assert_eq!(reopened.doc().unwrap().wb.theme.indexed_color(12), Some(0x46505a));
    assert_eq!(reopened.doc().unwrap().wb.active().unwrap().print.orientation, gridcraft_model::Orientation::Landscape);
    assert_eq!(reopened.doc().unwrap().wb.active().unwrap().print.header, "&LGridCraft&CRelatório");
    assert_eq!(formatting::load(&reopened, 0, RangeRef::parse("A1").unwrap(), formatting::Part::Font, "colorIndex").unwrap(), 5);
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn v40_print_pages_ranges_are_bounded() {
    let mut s = session();
    s.vba.preview_available = true;
    s.execute("range.setValues", json!({"range":"A1:B70","values":(0..70).map(|n|vec![json!(n),json!("row")]).collect::<Vec<_>>()})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"rowBreaks":[21,41],"printArea":"A1:B70"})).unwrap();
    let uid = s.doc().unwrap().uid;
    for opts in [json!({"preview":true,"from":0}), json!({"preview":true,"from":2,"to":1}), json!({"preview":true,"copies":1000})] {
        assert!(printing::print(&mut s, Target::Sheet(0), &json!([opts])).is_err());
    }
    printing::print(&mut s, Target::Sheet(0), &json!([{"preview":true,"from":2,"to":2}])).unwrap();
    workbook::complete(&mut s, uid, true).unwrap();
    let crate::UiRequest::VbaPrint(job) = s.ui_requests.pop().unwrap() else { panic!("expected print") };
    assert_eq!(job.pages, 1);
    assert_eq!(job.preview_info()["pageList"][0]["range"], "A21:B40");
}

#[test]
fn v40_palette_undo_restores_indexed_colors() {
    let mut s = session();
    s.grouped("Palette", |s| {
        palette::call(s, &json!([{"value":vec![0x010203;56]}]))?;
        Ok(())
    })
    .unwrap();
    formatting::set(&mut s, Target::Format(0, RangeRef::parse("A1").unwrap(), formatting::Part::Font), "colorIndex", &json!(5)).unwrap();
    assert_eq!(formatting::load(&s, 0, RangeRef::parse("A1").unwrap(), formatting::Part::Font, "colorIndex").unwrap(), 5);
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.theme.indexed_color(12), Some(0x0000ff));
}

#[test]
fn v40_fit_dimensions_do_not_disable_zoom_and_survive_xlsx_when_inactive() {
    let mut s = session();
    printing::page_setup(&mut s, 0, &params("fittopageswide", Some(json!(2)))).unwrap();
    printing::page_setup(&mut s, 0, &params("fittopagestall", Some(json!(false)))).unwrap();
    assert_eq!(printing::page_setup(&mut s, 0, &params("zoom", None)).unwrap(), 100);
    let (wb, _) = gridcraft_xlsx::read_xlsx(&gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap()).unwrap();
    assert_eq!(wb.active().unwrap().print.inactive_fit_to, Some((2, 0)));
    assert_eq!(wb.active().unwrap().print.fit_to, None);
    printing::page_setup(&mut s, 0, &params("zoom", Some(json!(false)))).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().print.fit_to, Some((2, 0)));
    printing::page_setup(&mut s, 0, &params("zoom", Some(json!(150)))).unwrap();
    printing::page_setup(&mut s, 0, &params("zoom", Some(json!(false)))).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().print.fit_to, Some((2, 0)));
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v40_palette_print_and_pagesetup_persist_and_failed_macro_does_not_write_pdf => [],
    );
}
