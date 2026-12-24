use super::*;
use egui_kittest::{Harness, kittest::Queryable};
fn harness(session: gridcraft_engine::Session, gpu: bool) -> Harness<'static, SheetApp> {
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    let builder = Harness::builder().with_size(egui::vec2(1440.0, 1000.0)).with_pixels_per_point(1.0);
    let builder = if gpu { builder.wgpu() } else { builder };
    builder.build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            super::super::show(app, ui.ctx());
        },
        app,
    )
}
fn new_session() -> gridcraft_engine::Session {
    let mut s = gridcraft_engine::Session::new();
    s.new_workbook();
    s
}
fn draft<'a>(h: &'a Harness<'_, SheetApp>) -> &'a Draft {
    let uid = h.state().session.active().unwrap().uid;
    h.state().vba_ui.editor.docs[&uid].designs.get("userform1").unwrap()
}
fn drag(h: &mut Harness<'_, SheetApp>, label: &str, delta: egui::Vec2) {
    let start = h.get_by_role_and_label(egui::Role::Button, label).rect().center();
    h.input_mut().events.push(egui::Event::PointerMoved(start));
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerMoved(start + delta * 0.4));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerMoved(start + delta));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: start + delta,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    h.run_steps(3);
}
fn create(h: &mut Harness<'_, SheetApp>) {
    h.run_steps(4);
    h.get_by_label("Form designer").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::Role::Button, "New UserForm").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::Role::Button, "Add TextBox").click();
    h.run_steps(3);
}
#[test]
fn designer_adds_containers_navigates_pages_and_inserts_children_in_selected_page() {
    let mut h = harness(new_session(), false);
    h.run_steps(4);
    h.get_by_label("Form designer").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::Role::Button, "New UserForm").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::Role::Button, "Add MultiPage").click();
    h.run_steps(3);
    h.get_by_label("Design page Page2").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::Role::Button, "Add TextBox").click();
    h.run_steps(3);
    let f = draft(&h).doc.form();
    assert_eq!(f.controls.iter().find(|c| c.name == "TextBox1").unwrap().parent.as_deref(), Some("Page2"));
    assert_eq!(f.controls.iter().find(|c| c.name == "MultiPage1").unwrap().value, 0);
    drag(&mut h, "Design control TextBox1", egui::vec2(20.0, 12.0));
    assert_eq!(draft(&h).doc.form().controls.iter().find(|c| c.name == "TextBox1").unwrap().left, 36.0);
    assert_eq!(draft(&h).doc.form().controls.iter().find(|c| c.name == "TextBox1").unwrap().top, 28.0);
}
#[test]
fn toolbox_canvas_properties_and_undo_edit_actual_lossless_source() {
    let mut h = harness(new_session(), false);
    create(&mut h);
    h.check_accessibility();
    assert_eq!(draft(&h).doc.form().controls[0].name, "TextBox1");
    drag(&mut h, "Design control TextBox1", egui::vec2(40.0, 32.0));
    assert_eq!(draft(&h).doc.form().controls[0].left, 56.0);
    assert_eq!(draft(&h).doc.form().controls[0].top, 48.0);
    drag(&mut h, "Resize TextBox1 4", egui::vec2(24.0, 16.0));
    assert_eq!(draft(&h).doc.form().controls[0].width, 124.0);
    assert_eq!(draft(&h).doc.form().controls[0].height, 40.0);
    h.get_by_role_and_label(egui::Role::TextInput, "Caption").focus();
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers { ctrl: true, command: true, ..Default::default() },
    });
    h.input_mut().events.push(egui::Event::Text("Amount".into()));
    h.run_steps(3);
    assert_eq!(draft(&h).doc.form().controls[0].caption, "Amount");
    h.get_by_role_and_label(egui::Role::Button, "Remove control").click();
    h.run_steps(3);
    assert!(draft(&h).doc.form().controls.is_empty());
    h.get_by_role_and_label(egui::Role::Button, "Undo design").click();
    h.run_steps(3);
    assert_eq!(draft(&h).doc.form().controls[0].caption, "Amount");
    assert!(h.state_mut().run("file.close", json!({})).is_err());
    h.get_by_role_and_label(egui::Role::Button, "Discard design changes").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::Role::Button, "Keep editing").click();
    h.run_steps(3);
    assert!(draft(&h).dirty());
    h.get_by_role_and_label(egui::Role::Button, "Discard design changes").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::Role::Button, "Discard design").click();
    h.run_steps(3);
    assert!(h.state().vba_ui.editor.docs[&h.state().session.active().unwrap().uid].designs.is_empty());
}
#[test]
fn every_supported_tool_inserts_a_named_selectable_control() {
    let mut h = harness(new_session(), false);
    create(&mut h);
    for kind in gridcraft_engine::vba::designer::KINDS {
        h.get_by_role_and_label(egui::Role::Button, &format!("Add {kind}")).click();
        h.run_steps(3);
        let selected = draft(&h).selected.unwrap();
        assert_eq!(draft(&h).doc.form().controls[selected].kind, kind);
        h.check_accessibility();
    }
    assert_eq!(draft(&h).doc.form().controls.len(), 14);
}
fn real_designer_save_keeps_vba_runs_control_events_and_roundtrips() {
    let mut s = new_session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("interpreter").into());
    s.execute("vba.saveModule", json!({"name":"Module1","source":"Public Sub ShowDesigner()\nUserForm1.Show vbModeless\nEnd Sub"})).unwrap();
    let mut h = harness(s, true);
    create(&mut h);
    drag(&mut h, "Design control TextBox1", egui::vec2(40.0, 32.0));
    drag(&mut h, "Resize TextBox1 4", egui::vec2(24.0, 16.0));
    h.get_by_role_and_label(egui::Role::Button, "Save form design").click();
    h.run_steps(4);
    assert!(!draft(&h).dirty());
    let code = "Private Sub TextBox1_Change()\nRange(\"A1\").Value=CDbl(Me.TextBox1.Value)\nEnd Sub";
    h.state_mut().run("vba.saveModule", json!({"name":"UserForm1","kind":"class","source":code})).unwrap();
    h.run_steps(4);
    let modules = h.state_mut().run("vba.modules", json!({})).unwrap();
    h.get_by_role_and_label(egui::Role::TextInput, "Caption").focus();
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers { ctrl: true, command: true, ..Default::default() },
    });
    h.input_mut().events.push(egui::Event::Text("Amount".into()));
    h.run_steps(3);
    h.get_by_role_and_label(egui::Role::Button, "Save form design").click();
    h.run_steps(4);
    assert!(!draft(&h).dirty());
    assert_eq!(h.state_mut().run("vba.modules", json!({})).unwrap(), modules);
    if let Some(path) = std::env::var_os("GRIDCRAFT_DESIGNER_SNAPSHOTS") {
        let path = std::path::Path::new(&path);
        std::fs::create_dir_all(path).unwrap();
        h.state_mut().ui.language = crate::i18n::Language::PtBr;
        for mode in ["light", "dark"] {
            h.state_mut().run("view.theme", json!({"mode":mode})).unwrap();
            h.run_steps(4);
            h.check_accessibility();
            h.render().unwrap().save(path.join(format!("VBA-Designer-{mode}.png"))).unwrap();
        }
    }
    h.state_mut().run("vba.run", json!({"name":"Module1.ShowDesigner"})).unwrap();
    h.state_mut().run("vba.formEvent", json!({"form":"UserForm1","control":"TextBox1","event":"Change","value":"77"})).unwrap();
    assert_eq!(
        h.state().session.active().unwrap().wb.sheets[0].cell(gridcraft_engine::core::CellRef::new(0, 0)).unwrap().value,
        gridcraft_engine::core::Value::Number(77.0)
    );
    let bytes = gridcraft_xlsx::write_xlsx(&h.state().session.active().unwrap().wb).unwrap();
    let wb = gridcraft_xlsx::read_xlsx(&bytes).unwrap().0;
    let mut fresh = gridcraft_engine::Session::new();
    fresh.new_workbook();
    fresh.active_mut().unwrap().wb = std::sync::Arc::new(wb);
    fresh.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    let value = fresh.execute("vba.formDesign", json!({"name":"UserForm1"})).unwrap();
    let doc = Document::parse(value["source"].as_str().unwrap().into()).unwrap();
    assert_eq!(doc.form().controls[0].left, 56.0);
    assert_eq!(doc.form().controls[0].width, 124.0);
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        real_designer_save_keeps_vba_runs_control_events_and_roundtrips => [],
    );
}
