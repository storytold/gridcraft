use super::*;
const SOURCE: &str = include_str!("../../../../../../examples/vba/ContainerDemo.frm");
#[test]
fn option_groups_are_scoped_to_their_container_and_invalid_page_updates_are_atomic() {
    let mut s = session();
    super::super::super::stash::set(Arc::make_mut(&mut s.doc_mut().unwrap().wb), "vbaform_containerdemo", SOURCE).unwrap();
    vba::prepare(&mut s).unwrap();
    for control in ["Retail", "Cash", "Wholesale"] {
        vba::form_call(&mut s, &json!({"form":"ContainerDemo","control":control,"op":"set","member":"value","value":true})).unwrap();
    }
    let uid = s.doc().unwrap().uid;
    let f = &s.vba.forms[&(uid, "containerdemo".into())].definition;
    assert_eq!(f.controls.iter().find(|c| c.name == "Retail").unwrap().value, false);
    assert_eq!(f.controls.iter().find(|c| c.name == "Cash").unwrap().value, true);
    let old = f.clone();
    assert!(vba::form_call(&mut s, &json!({"form":"ContainerDemo","control":"Tabs","op":"set","member":"value","value":2})).is_err());
    assert!(
        vba::form_call(&mut s, &json!({"form":"ContainerDemo","control":"Tabs","collection":"pages","op":"set","member":"value","value":1})).is_err()
    );
    assert_eq!(s.vba.forms[&(uid, "containerdemo".into())].definition, old);
}
fn live_container_collections_checkpoints_events_hidden_children_and_xlsm_roundtrip() {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    s.execute("vba.importForm", json!({"source":SOURCE})).unwrap();
    s.execute("vba.run", json!({"name":"ContainerDemo.Abrir"})).unwrap();
    s.execute("vba.run", json!({"name":"ContainerDemo.Inspecionar"})).unwrap();
    for (at, v) in [
        ("B1", Value::Number(2.)),
        ("C1", Value::text("Summary")),
        ("D1", Value::Number(2.)),
        ("E1", Value::text("Products")),
        ("F1", Value::text("Summary")),
        ("G1", Value::Number(1.)),
        ("H1", Value::text("Customers")),
        ("I1", Value::Number(3.)),
    ] {
        assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(at).unwrap()), v, "{at}");
    }
    assert!(s.execute("vba.formEvent", json!({"form":"ContainerDemo","control":"Confirm","event":"Click"})).is_err());
    s.execute("vba.formEvent", json!({"form":"ContainerDemo","control":"Tabs","event":"Click","value":1})).unwrap();
    s.execute("vba.formEvent", json!({"form":"ContainerDemo","control":"Confirm","event":"Click"})).unwrap();
    assert!(s.execute("vba.formEvent", json!({"form":"ContainerDemo","control":"AddProduct","event":"Click"})).is_err());
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("A1").unwrap()), Value::Number(1.));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("A3").unwrap()), Value::text("Pedido confirmado"));
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let wb = gridcraft_xlsx::read_xlsx(&bytes).unwrap().0;
    let mut reopened = session();
    reopened.doc_mut().unwrap().wb = Arc::new(wb);
    assert_eq!(reopened.execute("vba.formDesign", json!({"name":"ContainerDemo"})).unwrap()["source"], SOURCE);
}

fn live_vba_binary_container_import_events_and_xlsm_reopen() {
    let dir = std::path::PathBuf::from(std::env::var_os("GRIDCRAFT_TEST_FRM_FRX_DIR").unwrap());
    let source = std::fs::read_to_string(dir.join("NativeContainer.frm")).unwrap();
    let frx = crate::io::base64_encode(&std::fs::read(dir.join("NativeContainer.frx")).unwrap());
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    s.doc_mut().unwrap().trust = Trust::FromFile;
    assert!(!vba::enabled(&s));
    let result = s.execute("vba.importForm", json!({"source":source,"frx":frx})).unwrap();
    assert_eq!(result["controls"], 8);
    assert!(!vba::enabled(&s), "import is not macro consent");
    let before = s.doc().unwrap().wb.vba_project.clone();
    assert!(s.execute("vba.importForm", json!({"source":source,"frx":frx})).is_err());
    assert_eq!(before, s.doc().unwrap().wb.vba_project);
    assert!(s.execute("vba.importForm", json!({"source":source,"frx":"broken"})).is_err());
    assert_eq!(before, s.doc().unwrap().wb.vba_project);
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    s.execute("vba.run", json!({"name":"NativeContainer.Abrir"})).unwrap();
    s.execute("vba.run", json!({"name":"NativeContainer.Inspecionar"})).unwrap();
    assert!(s.execute("vba.formEvent", json!({"form":"NativeContainer","control":"Add","event":"Click"})).is_err());
    s.execute("vba.formEvent", json!({"form":"NativeContainer","control":"Confirm","event":"Click"})).unwrap();
    s.execute("vba.formEvent", json!({"form":"NativeContainer","control":"Save","event":"Click"})).unwrap();
    s.execute("vba.formEvent", json!({"form":"NativeContainer","control":"Tabs","event":"Click","value":1})).unwrap();
    s.execute("vba.formEvent", json!({"form":"NativeContainer","control":"Add","event":"Click"})).unwrap();
    assert!(s.execute("vba.formEvent", json!({"form":"NativeContainer","control":"Confirm","event":"Click"})).is_err());
    let sh = s.doc().unwrap().wb.active().unwrap();
    for (cell, value) in [
        ("A1", Value::Number(1.)),
        ("A2", Value::Number(21.)),
        ("A3", Value::text("Binary form confirmed")),
        ("A4", Value::text("Product added")),
        ("B1", Value::Number(2.)),
        ("C1", Value::text("Summary")),
        ("D1", Value::Number(2.)),
        ("E1", Value::Number(2.)),
    ] {
        assert_eq!(sh.value(CellRef::parse(cell).unwrap()), value, "{cell}");
    }
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let wb = gridcraft_xlsx::read_xlsx(&bytes).unwrap().0;
    assert_eq!(wb.vba_project, s.doc().unwrap().wb.vba_project);
    let mut reopened = session();
    reopened.doc_mut().unwrap().wb = Arc::new(wb);
    reopened.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    let forms = reopened.execute("vba.forms", json!({})).unwrap();
    assert_eq!(forms[0]["controls"].as_array().unwrap().len(), 8);
    assert_eq!(forms[0]["controls"][4]["parent"], "Tabs");
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_container_collections_checkpoints_events_hidden_children_and_xlsm_roundtrip => [],
        live_vba_binary_container_import_events_and_xlsm_reopen => ["GRIDCRAFT_TEST_FRM_FRX_DIR"],
    );
}
