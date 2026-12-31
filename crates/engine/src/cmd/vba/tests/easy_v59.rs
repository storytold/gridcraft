//! Original regression macros and fixtures, MIT OR Apache-2.0.
use super::*;

fn ready() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s
}
fn save(s: &mut Session, name: &str, source: &str, kind: &str) {
    s.execute("vba.saveModule", json!({"name":name,"source":source,"kind":kind})).unwrap();
}
fn modules(s: &mut Session) -> Json {
    s.execute("vba.modules", json!({})).unwrap()
}
fn has(modules: &Json, name: &str) -> bool {
    modules["modules"].as_array().unwrap().iter().any(|m| m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

fn live_v59_example_names_errors_filter_and_counta() {
    let mut s = ready();
    save(&mut s, "Easy59", include_str!("../../../../../../validation/v59/Easy59.bas"), "standard");
    s.execute("vba.run", json!({"name":"Easy59.Example"})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    for (address, expected) in [
        ("A1", Value::Number(1.0)),
        ("A4", Value::text("first")),
        ("A5", Value::text("Alpha,ALPINE")),
        ("A6", Value::text(" 20: 29")),
        ("D1", Value::Number(5.0)),
        ("D2", Value::Number(5.0)),
        ("D3", Value::Number(4.0)),
        ("D4", Value::text("Division by zero")),
        ("D5", Value::Number(11.0)),
        ("D6", Value::Number(0.0)),
        ("D7", Value::text("String()")),
        ("D8", Value::Number(-1.0)),
    ] {
        assert_eq!(sh.value(CellRef::parse(address).unwrap()), expected, "{address}");
    }
    let br = std::env::var("GRIDCRAFT_VBA_LOCALE").is_ok_and(|l| l.eq_ignore_ascii_case("pt-BR"));
    assert_eq!(sh.value(CellRef::parse("A2").unwrap()), Value::text(if br { "dezembro" } else { "December" }));
    assert_eq!(sh.value(CellRef::parse("A3").unwrap()), Value::text(if br { "segunda-feira" } else { "Monday" }));
    save(
        &mut s,
        "FilterState",
        "Private result As Variant\nSub Prepare()\nresult=Filter(Array(\"keep\",\"drop\"),\"keep\")\nEnd Sub\nSub ReadBack()\nRange(\"F1\").Value=TypeName(result)\nRange(\"F2\").Value=VarType(result)\nRange(\"F3\").Value=result(0)\nEnd Sub",
        "standard",
    );
    s.execute("vba.run", json!({"name":"FilterState.Prepare"})).unwrap();
    s.execute("vba.run", json!({"name":"FilterState.ReadBack"})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::parse("F1").unwrap()), Value::text("String()"));
    assert_eq!(sh.value(CellRef::parse("F2").unwrap()), Value::Number(8200.0));
    assert_eq!(sh.value(CellRef::parse("F3").unwrap()), Value::text("keep"));
}

fn live_v59_delete_module_is_undoable_and_resets_saved_runtime() {
    let mut s = ready();
    save(&mut s, "Counter", "Private n As Long\nSub Tick()\nn=n+1\nRange(\"A1\").Value=n\nEnd Sub", "standard");
    save(&mut s, "Helper", "Public Value As Long", "class");
    s.execute("vba.run", json!({"name":"Counter.Tick"})).unwrap();
    let uid = s.doc().unwrap().uid;
    assert!(s.vba.runtime.contains_key(&uid));
    s.execute("vba.deleteModule", json!({"name":"cOuNtEr"})).unwrap();
    assert!(!has(&modules(&mut s), "Counter"));
    assert!(has(&modules(&mut s), "Helper"));
    assert!(!s.vba.runtime.contains_key(&uid));
    assert!(s.execute("vba.run", json!({"name":"Counter.Tick"})).is_err());
    s.execute("edit.undo", json!({})).unwrap();
    assert!(has(&modules(&mut s), "Counter"));
    s.execute("edit.redo", json!({})).unwrap();
    assert!(!has(&modules(&mut s), "Counter"));
    s.execute("vba.deleteModule", json!({"name":"Helper"})).unwrap();
    assert!(!has(&modules(&mut s), "Helper"));
}

fn live_v59_delete_refuses_document_forms_invalid_missing_and_running_modules() {
    let mut s = ready();
    save(&mut s, "BookCode", "Public Sub Test()\nEnd Sub", "document");
    s.execute("vba.importForm", json!({"source":include_str!("../../../../../../examples/vba/Entry.frm")})).unwrap();
    let form = s.execute("vba.forms", json!({})).unwrap();
    let name = form.as_array().unwrap()[0]["name"].as_str().unwrap().to_owned();
    let before = s.doc().unwrap().wb.vba_project.clone();
    for target in ["BookCode", name.as_str(), "does_not_exist", "../invalid"] {
        assert!(s.execute("vba.deleteModule", json!({"name":target})).is_err(), "{target}");
        assert_eq!(s.doc().unwrap().wb.vba_project, before);
    }
    save(&mut s, "Waiter", "Sub Wait()\nDo\nDoEvents\nLoop\nEnd Sub", "standard");
    s.execute("vba.start", json!({"name":"Waiter.Wait"})).unwrap();
    assert!(s.vba.busy());
    assert!(s.execute("vba.deleteModule", json!({"name":"Waiter"})).is_err());
    s.execute("vba.cancel", json!({})).unwrap();
    assert!(has(&modules(&mut s), "Waiter"));
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v59_example_names_errors_filter_and_counta => [],
        live_v59_delete_module_is_undoable_and_resets_saved_runtime => [],
        live_v59_delete_refuses_document_forms_invalid_missing_and_running_modules => [],
    );
}
