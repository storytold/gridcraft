use super::*;
use egui_kittest::{Harness, kittest::Queryable};

#[cfg(not(target_arch = "wasm32"))]
fn events_v30_save_as_ui_flag_tracks_the_actual_picker() {
    let dir = std::env::temp_dir().join(format!("gridcraft-v30-picker-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("picker.xlsm");
    let target = file.to_string_lossy().into_owned();
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    session.execute("vba.saveModule",json!({"name":"Book","kind":"document","source":"Private Sub Workbook_BeforeSave(ByVal SaveAsUI As Boolean,Cancel As Boolean)\nRange(\"K1\").Value=SaveAsUI\nEnd Sub"})).unwrap();
    let mut app = SheetApp::new(session, crate::Services { pick_save: Some(Box::new(move |_| Some(target.clone()))), ..Default::default() });
    app.run("file.saveAs", json!({})).unwrap();
    assert!(file.is_file());
    let get = |app: &SheetApp| app.session.doc().unwrap().wb.active().unwrap().value(gridcraft_engine::core::CellRef::parse("K1").unwrap());
    assert_eq!(get(&app), gridcraft_engine::core::Value::Bool(true));
    app.run("file.save", json!({})).unwrap();
    assert_eq!(get(&app), gridcraft_engine::core::Value::Bool(false));
    app.run("file.saveAs", json!({"path":dir.join("direct.xlsm")})).unwrap();
    assert_eq!(get(&app), gridcraft_engine::core::Value::Bool(false));
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
fn events_v30_quit_clean_workbook_respects_veto_and_retries() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    session.execute("vba.saveModule",json!({"name":"Book","kind":"document","source":"Public allowClose As Boolean\nPublic visits As Long\nPrivate Sub Workbook_BeforeClose(Cancel As Boolean)\nvisits=visits+1\nCancel=Not allowClose\nEnd Sub"})).unwrap();
    session
        .execute(
            "vba.saveModule",
            json!({"name":"Control","source":"Sub Allow()\nBook.allowClose=True\nEnd Sub\nSub Report()\nRange(\"K1\").Value=Book.visits\nEnd Sub"}),
        )
        .unwrap();
    let d = session.doc_mut().unwrap();
    d.saved = d.wb.clone();
    let mut app = SheetApp::new(session, Default::default());
    let ctx = egui::Context::default();
    app.request_quit(&ctx);
    assert!(!app.allow_close);
    assert_eq!(app.session.documents().len(), 1);
    assert!(app.dialog.is_none());
    app.run("vba.run", json!({"name":"Control.Report"})).unwrap();
    assert_eq!(
        app.session.doc().unwrap().wb.active().unwrap().value(gridcraft_engine::core::CellRef::parse("K1").unwrap()),
        gridcraft_engine::core::Value::Number(1.)
    );
    app.run("vba.run", json!({"name":"Control.Allow"})).unwrap();
    let d = app.session.doc_mut().unwrap();
    d.saved = d.wb.clone();
    app.request_quit(&ctx);
    assert!(app.allow_close);
    assert_eq!(app.session.documents().len(), 1);
    app.run("vba.run", json!({"name":"Control.Report"})).unwrap();
    assert_eq!(
        app.session.doc().unwrap().wb.active().unwrap().value(gridcraft_engine::core::CellRef::parse("K1").unwrap()),
        gridcraft_engine::core::Value::Number(2.)
    );
}
#[cfg(not(target_arch = "wasm32"))]
fn events_v30_save_veto_cannot_close_even_when_handler_marks_saved() {
    let dir = std::env::temp_dir().join(format!("gridcraft-v30-ui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("veto.xlsm");
    std::fs::write(&file, b"sentinel").unwrap();
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    session.execute("vba.saveModule",json!({"name":"Book","kind":"document","source":"Private Sub Workbook_BeforeSave(ByVal SaveAsUI As Boolean,Cancel As Boolean)\nMe.Saved=True\nCancel=True\nEnd Sub"})).unwrap();
    session.doc_mut().unwrap().path = Some(file.to_string_lossy().into_owned());
    let mut app = SheetApp::new(session, Default::default());
    let ctx = egui::Context::default();
    assert_eq!(app.run("file.close", json!({})).unwrap()["dirty"], true);
    app.answer_save_changes(crate::SaveAnswer::Save, false, &ctx);
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(std::fs::read(&file).unwrap(), b"sentinel");
    assert!(!app.allow_close);
    std::fs::remove_dir_all(dir).unwrap();
}

fn module(name: &str, source: &str) -> Module {
    Module {
        name: name.into(),
        kind: Kind::Standard,
        source: source.into(),
        procedures: Vec::new(),
        executable: Vec::new(),
        symbols: Vec::new(),
        symbols_truncated: false,
    }
}

#[test]
fn refresh_preserves_unsaved_tabs_and_marks_external_conflicts() {
    let mut draft = Draft { modules: vec![module("Sales", "Sub Sale()\nEnd Sub")], ..Default::default() };
    draft.open("Sales", Kind::Standard, None).unwrap();
    draft.active_mut().unwrap().source.push_str("\n' local edit");
    let local = draft.active().unwrap().source.clone();
    draft.accept(vec![module("Sales", "Sub Sale()\n' remote edit\nEnd Sub")]);
    assert_eq!(draft.active().unwrap().source, local);
    assert!(draft.active().unwrap().conflict);
    draft.open("Module1", Kind::Standard, None).unwrap();
    draft.open("Sales", Kind::Standard, None).unwrap();
    assert_eq!(draft.active().unwrap().source, local);
}

#[test]
fn clean_tabs_follow_refresh_and_new_names_are_case_insensitive() {
    let mut draft = Draft { modules: vec![module("mOdUlE2", "old")], ..Default::default() };
    draft.open("mOdUlE2", Kind::Standard, None).unwrap();
    draft.accept(vec![module("mOdUlE2", "new")]);
    assert_eq!(draft.active().unwrap().source, "new");
    assert!(!draft.active().unwrap().dirty());
    draft.new_module(Kind::Standard).unwrap();
    assert_eq!(draft.active().unwrap().name, "Module3");
    for _ in 0..MAX_TABS {
        let _ = draft.new_module(Kind::Class);
    }
    assert_eq!(draft.buffers.len(), MAX_TABS);
    assert!(draft.new_module(Kind::Class).is_err());
}

#[test]
fn project_limits_and_unicode_output_do_not_silently_truncate_source() {
    assert!(
        parse_modules(&json!({"modules":[{"name":"A","kind":"standard","source":"ok"},{"name":"a","kind":"standard","source":"other"}]})).is_err()
    );
    assert!(parse_modules(&json!({"modules":[{"name":"A","kind":"standard","source":"x".repeat(MAX_SOURCE+1)}]})).is_err());
    let mut draft = Draft::default();
    for _ in 0..100 {
        draft.record("error", &"ç".repeat(9000));
    }
    assert_eq!(draft.output.len(), 32);
    assert!(draft.output.iter().all(|s| s.len() < 4200 && s.ends_with('…')));
}

fn harness() -> Harness<'static, SheetApp> {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    Harness::builder().with_size(egui::vec2(1200.0, 850.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            show(app, ui.ctx());
        },
        app,
    )
}

#[test]
fn maximized_editor_tracks_viewport_and_restores_without_losing_source() {
    let mut h = harness();
    h.run_steps(4);
    let uid = h.state().session.active().unwrap().uid;
    let full_rect = |h: &Harness<'_, SheetApp>| h.ctx.memory(|m| m.area_rect(egui::Id::unique("vba_workbench_full"))).unwrap();
    let rect = full_rect(&h);
    assert!((rect.min - h.ctx.content_rect().min).length() < 1.0);
    assert!((rect.size() - h.ctx.content_rect().size()).length() < 1.0);
    h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap().active_mut().unwrap().source = "' keep my source".into();
    h.set_size(egui::vec2(1000.0, 700.0));
    h.run_steps(4);
    assert!((full_rect(&h).size() - egui::vec2(1000.0, 700.0)).length() < 1.0);
    h.get_by_role_and_label(egui::Role::Button, "Restore editor window").click();
    h.run_steps(4);
    assert!(!h.state().vba_ui.editor.docs[&uid].maximized);
    h.get_by_role_and_label(egui::Role::Button, "Fill workspace").click();
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&uid].maximized);
    h.get_by_role_and_label(egui::Role::Button, "Back to sheet").click();
    h.run_steps(3);
    assert!(!h.state().vba_ui.open);
    h.state_mut().vba_ui.open = true;
    h.run_steps(4);
    assert_eq!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source, "' keep my source");
    h.check_accessibility();
}

#[test]
fn compact_toolbar_restores_hidden_regions_and_switches_pages() {
    let mut h = harness();
    h.run_steps(4);
    let uid = h.state().session.active().unwrap().uid;
    h.get_by_role_and_label(egui::Role::Button, "Project Explorer").click();
    h.run_steps(3);
    assert!(!h.state().vba_ui.editor.docs[&uid].explorer);
    h.get_by_role_and_label(egui::Role::Button, "Properties").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::Role::Button, "Properties").click();
    h.run_steps(3);
    assert!(h.state().vba_ui.editor.docs[&uid].explorer);
    assert!(h.state().vba_ui.editor.docs[&uid].properties);
    h.get_by_role_and_label(egui::Role::Button, "Show form preview").click();
    h.run_steps(3);
    assert!(h.state().vba_ui.editor.docs[&uid].page == Page::Form);
    h.get_by_role_and_label(egui::Role::Button, "Show code").click();
    h.run_steps(3);
    assert!(h.state().vba_ui.editor.docs[&uid].page == Page::Code);
    h.check_accessibility();
}

#[test]
fn dirty_tab_close_requires_a_visible_discard_decision() {
    let mut h = harness();
    h.run_steps(3);
    h.get_by_label("Close Module1").click();
    h.run_steps(3);
    let uid = h.state().session.active().unwrap().uid;
    assert_eq!(h.state().vba_ui.editor.docs[&uid].buffers.len(), 1);
    h.get_by_label("Keep editing").click();
    h.run_steps(3);
    assert_eq!(h.state().vba_ui.editor.docs[&uid].buffers.len(), 1);
    h.get_by_label("Close Module1").click();
    h.run_steps(3);
    h.get_by_label("Discard and close").click();
    h.run_steps(3);
    assert!(h.state().vba_ui.editor.docs[&uid].buffers.is_empty());
}

#[test]
fn workbook_switches_keep_independent_module_drafts() {
    let mut h = harness();
    h.run_steps(3);
    let first = h.state().session.active().unwrap().uid;
    h.state_mut().vba_ui.editor.docs.get_mut(&first).unwrap().active_mut().unwrap().source = "first draft".into();
    h.state_mut().session.new_workbook();
    h.run_steps(3);
    let second = h.state().session.active().unwrap().uid;
    assert_ne!(first, second);
    h.state_mut().vba_ui.editor.docs.get_mut(&second).unwrap().active_mut().unwrap().source = "second draft".into();
    h.state_mut().session.execute("window.activate", json!({"doc":first})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().vba_ui.editor.docs[&first].active().unwrap().source, "first draft");
    assert_eq!(h.state().vba_ui.editor.docs[&second].active().unwrap().source, "second draft");
}

#[test]
fn closing_and_quitting_do_not_drop_unsaved_vba_source() {
    let mut h = harness();
    h.run_steps(3);
    let uid = h.state().session.active().unwrap().uid;
    h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap().active_mut().unwrap().source = "' keep this draft".into();
    assert!(h.state_mut().run("file.close", json!({})).unwrap_err().contains("unsaved source"));
    assert!(super::super::guard_quit(h.state_mut()));
    assert!(matches!(h.state_mut().close_decision(&egui::Context::default()), craft_ui::shell::embed::CloseDecision::Hold));
    assert_eq!(h.state().session.documents().len(), 1);
    h.state_mut().session.new_workbook();
    assert!(h.state_mut().run("window.close", json!({"doc":uid})).is_err());
    h.state_mut().run("window.close", json!({"doc":uid,"force":true})).unwrap();
    assert!(h.state().session.document_index(uid).is_none());
    assert!(!super::super::guard_quit(h.state_mut()));
}

#[test]
fn form_preview_is_accessible_and_selects_a_real_control_definition() {
    let mut h = harness();
    h.run_steps(3);
    let uid = h.state().session.active().unwrap().uid;
    let form = vba::Form::parse(
        "Begin VB.UserForm Module1\nCaption = \"Preview\"\nBegin MSForms.TextBox Amount\nLeft = 200\nTop = 200\nWidth = 1800\nHeight = 400\nEnd\nEnd",
    )
    .unwrap();
    h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap().forms = vec![form];
    h.get_by_label("Form preview").click();
    h.run_steps(3);
    h.check_accessibility();
    h.get_by_label("Inspect Amount").click();
    h.run_steps(3);
    assert_eq!(h.state().vba_ui.editor.docs[&uid].selected_control, Some(0));
}

#[cfg(not(target_arch = "wasm32"))]
fn real_interpreter_save_conflicts_and_sheet_bindings_survive_reordering() {
    let executable = std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA");
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(executable.into());
    session.execute("vba.saveModule", json!({"name":"Sales","source":"Public Sub Sale()\nRange(\"A1\").Value=1\nEnd Sub"})).unwrap();
    let mut app = SheetApp::new(session, Default::default());
    let mut draft = Draft::default();
    refresh(&mut app, &mut draft).unwrap();
    draft.seen = true;
    draft.open("Sales", Kind::Standard, None).unwrap();
    draft.active_mut().unwrap().source = "Public Sub Sale()\nRange(\"A1\").Value=2\nEnd Sub".into();
    app.run("vba.saveModule", json!({"name":"Sales","source":"Public Sub Sale()\nRange(\"A1\").Value=3\nEnd Sub"})).unwrap();
    assert!(save(&mut app, &mut draft).unwrap_err().contains("changed outside"));
    assert!(app.run("vba.modules", json!({})).unwrap()["modules"][0]["source"].as_str().unwrap().contains("Value=3"));
    let sheet = app.session.active().unwrap().wb.sheets[0].uid;
    draft.open("SalesSheet", Kind::Document, Some(Target::Sheet(sheet))).unwrap();
    draft.active_mut().unwrap().source = "Public Sub WriteValue()\nRange(\"A2\").Value=7\nEnd Sub".into();
    app.run("home.insertSheet", json!({"name":"Other","before":0})).unwrap();
    save(&mut app, &mut draft).unwrap();
    let wb = &app.session.active().unwrap().wb;
    assert_eq!(wb.sheets.iter().find(|s| s.uid == sheet).unwrap().code_name.as_deref(), Some("SalesSheet"));
    assert!(wb.sheets.iter().filter(|s| s.uid != sheet).all(|s| s.code_name.as_deref() != Some("SalesSheet")));
    app.run("vba.run", json!({"name":"SalesSheet.WriteValue"})).unwrap();
    assert_eq!(
        app.session.active().unwrap().wb.sheets[app.session.active().unwrap().wb.active_sheet()]
            .cell(gridcraft_engine::core::CellRef::new(1, 0))
            .map(|c| c.value.clone()),
        Some(gridcraft_engine::core::Value::Number(7.0))
    );
}

#[cfg(not(target_arch = "wasm32"))]
fn real_editor_navigation_save_run_and_preview() {
    let executable = std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA");
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(executable.into());
    session
        .execute("vba.saveModule", json!({"name":"Module1","source":"Option Explicit\nPublic Sub Fill()\nRange(\"A1\").Value=42\nEnd Sub"}))
        .unwrap();
    session
        .execute(
            "vba.saveModule",
            json!({"name":"Counter","kind":"class","source":include_str!(concat!(env!("CARGO_MANIFEST_DIR"),"/../../examples/vba/Counter.cls"))}),
        )
        .unwrap();
    session.execute("vba.importForm", json!({"source":include_str!(concat!(env!("CARGO_MANIFEST_DIR"),"/../../examples/vba/Entry.frm"))})).unwrap();
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    let mut h = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_pixels_per_point(1.0).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    h.check_accessibility();
    h.get_by_label("Open module Module1").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::Role::MultilineTextInput, "VBA source").focus();
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers { ctrl: true, command: true, ..Default::default() },
    });
    h.input_mut().events.push(egui::Event::Text("Option Explicit\nPublic Sub Fill()\nRange(\"A1\").Value=99\nEnd Sub".into()));
    h.run_steps(4);
    h.get_by_label("Save module").click();
    h.run_steps(4);
    assert!(!h.state().vba_ui.editor.docs[&h.state().session.active().unwrap().uid].active().unwrap().dirty());
    h.get_by_label("Run selected macro").click();
    h.run_steps(4);
    for _ in 0..200 {
        if !h.state().session.vba.busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.run_steps(3);
    }
    assert!(!h.state().session.vba.busy());
    assert_eq!(
        h.state().session.active().unwrap().wb.sheets[0].cell(gridcraft_engine::core::CellRef::new(0, 0)).map(|c| c.value.clone()),
        Some(gridcraft_engine::core::Value::Number(99.0))
    );
    let capture = |h: &mut Harness<'_, SheetApp>, name: &str| {
        if let Some(path) = std::env::var_os("GRIDCRAFT_EDITOR_SNAPSHOTS") {
            let path = std::path::Path::new(&path);
            std::fs::create_dir_all(path).unwrap();
            h.state_mut().run("view.theme", json!({"mode":"light"})).unwrap();
            h.state_mut().ui.language = Language::PtBr;
            h.run_steps(4);
            h.render().unwrap().save(path.join(name)).unwrap();
            h.state_mut().run("view.theme", json!({"mode":"dark"})).unwrap();
            h.run_steps(4);
            assert_eq!(h.ctx.theme(), egui::Theme::Dark);
            h.render().unwrap().save(path.join(name.replace(".png", "-Dark.png"))).unwrap();
            h.state_mut().run("view.theme", json!({"mode":"light"})).unwrap();
            h.state_mut().ui.language = Language::En;
            h.run_steps(4);
        }
    };
    capture(&mut h, "VBA-Editor-Code.png");
    h.get_by_label("Open module Entry").click();
    h.run_steps(4);
    h.get_by_label("Form preview").click();
    h.run_steps(4);
    h.check_accessibility();
    h.get_by_label("Inspect Amount").click();
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&h.state().session.active().unwrap().uid].selected_control.is_some());
    capture(&mut h, "VBA-Editor-Form.png");
}

#[cfg(not(target_arch = "wasm32"))]
fn real_debugger_gutter_step_stack_resume_cancel_and_render() {
    let source = "Sub Main()\nDim n As Long\nn=3\nRange(\"A1\").Value=n\nCall Add(n)\nRange(\"A2\").Value=n\nEnd Sub\nSub Add(ByRef n As Long)\nn=n+4\nEnd Sub";
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    session.execute("vba.saveModule", json!({"name":"Module1","source":source})).unwrap();
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    let mut h = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_pixels_per_point(1.0).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            super::super::show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    h.get_by_label("Toggle breakpoint at line 6").click();
    h.run_steps(3);
    let uid = h.state().session.active().unwrap().uid;
    assert!(h.state().vba_ui.editor.docs[&uid].breakpoints.contains(&("module1".into(), 6)));
    fn wait(h: &mut Harness<'_, SheetApp>) {
        for _ in 0..500 {
            h.run_steps(2);
            if vba::debug_state(&h.state().session)["paused"] == true {
                h.run_steps(3);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("UI failed to pause: {:?}", h.state().vba_ui.editor.docs.values().next().map(|d| &d.output));
    }
    h.get_by_label("Run selected macro").click();
    wait(&mut h);
    assert_eq!(vba::debug_state(&h.state().session)["snapshot"]["frames"][0]["line"], 6);
    let before = h.state().vba_ui.editor.docs[&uid].active().unwrap().source.clone();
    h.get_by_role_and_label(egui::Role::MultilineTextInput, "VBA source").focus();
    h.input_mut().events.push(egui::Event::Text("cannot edit paused source".into()));
    h.run_steps(3);
    assert_eq!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source, before);
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::F8,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    wait(&mut h);
    assert_eq!(vba::debug_state(&h.state().session)["snapshot"]["frames"].as_array().unwrap().len(), 2);
    assert_eq!(h.state().vba_ui.editor.docs[&uid].active().unwrap().position.0, 10);
    h.get_by_label("Inspect VBA frame 1").click();
    // Inspect renews the interpreter RPC; frame selection is local before the
    // renewed paused snapshot arrives. Wait for that state, not three UI frames.
    wait(&mut h);
    assert_eq!(h.state().vba_ui.editor.docs[&uid].debug_frame, 1);
    h.get_by_label("Inspect VBA frame 0").click();
    wait(&mut h);
    assert_eq!(h.state().vba_ui.editor.docs[&uid].debug_frame, 0);
    h.check_accessibility();
    fn capture(h: &mut Harness<'_, SheetApp>, name: &str) {
        if let Some(dir) = std::env::var_os("GRIDCRAFT_DEBUGGER_SNAPSHOTS") {
            std::fs::create_dir_all(&dir).unwrap();
            h.state_mut().ui.language = Language::PtBr;
            h.run_steps(4);
            h.render().unwrap().save(std::path::Path::new(&dir).join(name)).unwrap();
            h.state_mut().ui.language = Language::En;
            h.run_steps(3);
        }
    }
    capture(&mut h, "VBA-Debugger-Light.png");
    h.get_by_label("Step out").click();
    wait(&mut h);
    assert_eq!(vba::debug_state(&h.state().session)["snapshot"]["frames"][0]["locals"][0]["value"], "7");
    h.get_by_label("Run selected macro").click();
    for _ in 0..500 {
        h.run_steps(2);
        if !h.state().session.vba.busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!h.state().session.vba.busy());
    let cell = |h: &Harness<'_, SheetApp>, row| h.state().session.active().unwrap().wb.sheets[0].value(gridcraft_engine::core::CellRef::new(row, 0));
    assert_eq!(cell(&h, 1), gridcraft_engine::core::Value::Number(7.0));
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&h, 0), gridcraft_engine::core::Value::Empty);
    h.state_mut().run("view.theme", json!({"mode":"dark"})).unwrap();
    h.run_steps(4);
    h.get_by_label("Run selected macro").click();
    wait(&mut h);
    h.get_by_label("Step into").click();
    wait(&mut h);
    capture(&mut h, "VBA-Debugger-Dark.png");
    h.get_by_label("Stop").click();
    h.run_steps(4);
    assert!(!h.state().session.vba.busy());
    assert_eq!(cell(&h, 0), gridcraft_engine::core::Value::Empty);
}

#[test]
fn procedure_navigation_counts_unicode_characters_and_crlf() {
    assert_eq!(debugger::line_start("' ação\r\nSub Test()\nEnd Sub", 2), 8);
    assert_eq!(debugger::line_start("α\nβ\nγ", 3), 4);
    assert_eq!(debugger::line_start("α", 99), 1);
}

#[cfg(not(target_arch = "wasm32"))]
fn real_language_types_gosub_resume_debugger_preview_and_cells() {
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/LanguageDemo.bas"));
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    session.execute("vba.saveModule", json!({"name":"Pedidos","source":source})).unwrap();
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    let mut h = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_pixels_per_point(1.0).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            super::super::show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    let uid = h.state().session.active().unwrap().uid;
    let d = &h.state().vba_ui.editor.docs[&uid];
    let source = &d.active().unwrap().source;
    let line = source.lines().position(|l| l.trim().starts_with("Range(\"A1\")")).unwrap() + 1;
    let caret = debugger::line_start(source, line);
    h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap().active_mut().unwrap().caret = Some(caret);
    h.run_steps(4);
    h.get_by_label(&format!("Toggle breakpoint at line {line}")).click();
    h.run_steps(3);
    h.get_by_label("Run selected macro").click();
    for _ in 0..500 {
        h.run_steps(2);
        if vba::debug_state(&h.state().session)["paused"] == true {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let state = vba::debug_state(&h.state().session);
    assert_eq!(state["paused"], true);
    let rows = state["snapshot"]["frames"][0]["locals"].as_array().unwrap();
    assert!(rows.iter().any(|v| v["name"] == "pedido" && v["value"] == "<Type Produto: 3 fields>"));
    h.run_steps(3);
    h.check_accessibility();
    if let Some(dir) = std::env::var_os("GRIDCRAFT_LANGUAGE_SNAPSHOTS") {
        std::fs::create_dir_all(&dir).unwrap();
        h.state_mut().ui.language = Language::PtBr;
        h.run_steps(4);
        h.render().unwrap().save(std::path::Path::new(&dir).join("VBA-Language-v13.png")).unwrap();
        h.state_mut().ui.language = Language::En;
        h.run_steps(3);
    }
    h.get_by_label("Run selected macro").click();
    for _ in 0..500 {
        h.run_steps(2);
        if !h.state().session.vba.busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!h.state().session.vba.busy());
    let sheet = &h.state().session.active().unwrap().wb.sheets[0];
    for (col, n) in [(1, 3.0), (2, 9.0), (3, 6.25)] {
        assert_eq!(sheet.value(gridcraft_engine::core::CellRef::new(0, col)), gridcraft_engine::core::Value::Number(n));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn real_events_interface_debugs_inside_handler_and_renders() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    for (name, kind, source) in [
        ("IProgress", "class", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/events/IProgress.cls"))),
        ("Progress", "class", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/events/Progress.cls"))),
        ("Audit", "class", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/events/Audit.cls"))),
        ("EventsDemo", "standard", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/vba/events/EventsDemo.bas"))),
    ] {
        session.execute("vba.saveModule", json!({"name":name,"kind":kind,"source":source})).unwrap();
    }
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    let mut h = Harness::builder().with_size(egui::vec2(1440., 900.)).with_pixels_per_point(1.).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            super::super::show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    let uid = h.state().session.active().unwrap().uid;
    h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap().macro_name = "EventsDemo.DemonstrarEventos".into();
    h.get_by_label("Open module Audit").click();
    h.run_steps(4);
    let source = &h.state().vba_ui.editor.docs[&uid].active().unwrap().source;
    let line = source.lines().position(|l| l.trim().starts_with("Range(\"B1\")")).unwrap() + 1;
    h.get_by_label(&format!("Toggle breakpoint at line {line}")).click();
    h.run_steps(3);
    h.get_by_label("Run selected macro").click();
    for _ in 0..500 {
        h.run_steps(2);
        if vba::debug_state(&h.state().session)["paused"] == true {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let state = vba::debug_state(&h.state().session);
    assert_eq!(state["paused"], true);
    assert_eq!(state["snapshot"]["frames"].as_array().unwrap().len(), 3);
    assert_eq!(state["snapshot"]["frames"][0]["procedure"], "feed_Changed");
    h.run_steps(4);
    h.check_accessibility();
    if let Some(dir) = std::env::var_os("GRIDCRAFT_EVENTS_SNAPSHOTS") {
        std::fs::create_dir_all(&dir).unwrap();
        h.state_mut().ui.language = Language::PtBr;
        h.run_steps(4);
        h.render().unwrap().save(std::path::Path::new(&dir).join("VBA-Events-v14.png")).unwrap();
        h.state_mut().ui.language = Language::En;
        h.run_steps(3);
    }
    h.get_by_label("Run selected macro").click();
    for _ in 0..500 {
        h.run_steps(2);
        if !h.state().session.vba.busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!h.state().session.vba.busy());
    let sheet = &h.state().session.active().unwrap().wb.sheets[0];
    assert_eq!(sheet.value(gridcraft_engine::core::CellRef::new(0, 0)), gridcraft_engine::core::Value::Number(3.));
    assert_eq!(sheet.value(gridcraft_engine::core::CellRef::new(0, 1)), gridcraft_engine::core::Value::Number(1.));
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn binary_file_permission_controls_authorize_and_revoke_one_file() {
    let path = std::env::temp_dir().join(format!("gridcraft-ui-file-{}.bin", std::process::id()));
    std::fs::write(&path, [0u8]).unwrap();
    let mut h = harness();
    h.run_steps(3);
    h.get_by_label("Permissions").click();
    h.run_steps(3);
    h.get_by_label("Binary data file").click();
    h.run_steps(3);
    h.check_accessibility();
    h.get_by_role_and_label(egui::Role::TextInput, "Authorized file path").focus();
    h.input_mut().events.push(egui::Event::Text(path.to_string_lossy().into_owned()));
    h.run_steps(3);
    h.get_by_label("Authorize file").click();
    h.run_steps(3);
    assert_eq!(h.state_mut().session.execute("vba.filesStatus", json!({})).unwrap()["configured"], true);
    if let Some(dir) = std::env::var_os("GRIDCRAFT_IO_SNAPSHOTS") {
        std::fs::create_dir_all(&dir).unwrap();
        h.state_mut().ui.language = crate::i18n::Language::PtBr;
        h.run_steps(3);
        h.get_by_label("Arquivo de dados binários").click();
        h.run_steps(3);
        h.render().unwrap().save(std::path::Path::new(&dir).join("VBA-File-Permissions-v17.png")).unwrap();
        h.state_mut().ui.language = crate::i18n::Language::En;
        h.run_steps(3);
    }
    h.get_by_label("Revoke file").click();
    h.run_steps(3);
    assert_eq!(h.state_mut().session.execute("vba.filesStatus", json!({})).unwrap()["configured"], false);
    let _ = std::fs::remove_file(path);
}

fn import_binary_files_from_editor_then_click_native_pages_and_controls() {
    let dir = std::path::PathBuf::from(std::env::var_os("GRIDCRAFT_TEST_FRM_FRX_DIR").unwrap());
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    let uid = session.active().unwrap().uid;
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    let draft = app.vba_ui.editor.docs.entry(uid).or_default();
    draft.page = Page::Import;
    draft.import_frm = dir.join("NativeContainer.frm").to_string_lossy().into();
    draft.import_frx = dir.join("NativeContainer.frx").to_string_lossy().into();
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 900.0)).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            crate::vba_ui::show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    h.check_accessibility();
    assert!(h.query_by_role_and_label(egui::Role::TextInput, "FRM path").is_some());
    assert!(h.query_by_role_and_label(egui::Role::TextInput, "FRX path").is_some());
    h.get_by_role_and_label(egui::Role::Button, "Import files").click();
    h.run_steps(4);
    assert!(h.state().session.active().unwrap().wb.vba_project.is_some(), "{:?}", h.state().vba_ui.editor.docs[&uid].output);
    if let Some(dir) = std::env::var_os("GRIDCRAFT_CONTAINERS_SNAPSHOTS") {
        std::fs::create_dir_all(&dir).unwrap();
        h.render().unwrap().save(std::path::Path::new(&dir).join("UserForm-Import-v19.png")).unwrap();
    }
    h.state_mut().vba_ui.open = false;
    h.state_mut().run("vba.run", json!({"name":"NativeContainer.Abrir"})).unwrap();
    h.run_steps(4);
    assert!(h.query_by_role_and_label(egui::Role::Button, "Add product").is_none());
    h.get_by_role_and_label(egui::Role::Button, "Confirm binary form").click();
    h.run_steps(4);
    h.get_by_role_and_label(egui::Role::Button, "Write amount").click();
    h.run_steps(4);
    h.get_by_role_and_label(egui::Role::Tab, "Products").click();
    h.run_steps(4);
    assert!(h.query_by_role_and_label(egui::Role::Button, "Confirm binary form").is_none());
    h.get_by_role_and_label(egui::Role::Button, "Add product").click();
    h.run_steps(4);
    let sheet = &h.state().session.active().unwrap().wb.sheets[0];
    use gridcraft_engine::core::{CellRef, Value};
    for (row, value) in
        [(0, Value::Number(1.)), (1, Value::Number(21.)), (2, Value::text("Binary form confirmed")), (3, Value::text("Product added"))]
    {
        assert_eq!(sheet.value(CellRef::new(row, 0)), value);
    }
    if let Some(dir) = std::env::var_os("GRIDCRAFT_CONTAINERS_SNAPSHOTS") {
        h.render().unwrap().save(std::path::Path::new(&dir).join("UserForms-Binary-v19.png")).unwrap();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn real_debugger_watch_immediate_condition_and_render() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    session.execute("vba.saveModule", json!({"name":"DebugDemo","source":"Sub Main()\nDim n As Long\nn=3\nCall Add(n)\nRange(\"A1\").Value=n\nEnd Sub\nSub Add(ByRef n As Long)\nn=n+4\nEnd Sub"})).unwrap();
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    let mut h = Harness::builder().with_size(egui::vec2(1440.0, 1000.0)).with_pixels_per_point(1.0).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            super::super::show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    let uid = h.state().session.active().unwrap().uid;
    let d = h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap();
    d.open("DebugDemo", Kind::Standard, None).unwrap();
    d.macro_name = "DebugDemo.Main".into();
    d.breakpoints.insert(("debugdemo".into(), 5));
    d.breakpoint_options.insert(("debugdemo".into(), 5), BreakpointOptions { condition: "n=3".into(), ..Default::default() });
    d.watches.push("n*2".into());
    h.run_steps(3);
    fn wait(h: &mut Harness<'_, SheetApp>) {
        for _ in 0..1000 {
            h.run_steps(2);
            if vba::debug_state(&h.state().session)["paused"] == true {
                h.run_steps(3);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("UI failed to pause");
    }
    h.get_by_label("Run selected macro").click();
    wait(&mut h);
    assert_eq!(vba::debug_state(&h.state().session)["snapshot"]["watches"][0]["result"]["value"], "6");
    h.get_by_label("Watches").click();
    h.run_steps(3);
    h.check_accessibility();
    fn capture(h: &mut Harness<'_, SheetApp>, name: &str) {
        if let Some(dir) = std::env::var_os("GRIDCRAFT_DEBUGGER_SNAPSHOTS") {
            std::fs::create_dir_all(&dir).unwrap();
            h.state_mut().ui.language = Language::PtBr;
            h.run_steps(4);
            h.render().unwrap().save(std::path::Path::new(&dir).join(name)).unwrap();
            h.state_mut().ui.language = Language::En;
            h.run_steps(3);
        }
    }
    capture(&mut h, "VBA-v20-Watches.png");
    h.get_by_label("Immediate").click();
    h.run_steps(3);
    h.get_by_label("Immediate command").focus();
    h.input_mut().events.push(egui::Event::Text("n=10".into()));
    h.run_steps(3);
    h.get_by_label("Execute command").click();
    wait(&mut h);
    assert_eq!(vba::debug_state(&h.state().session)["snapshot"]["watches"][0]["result"]["value"], "20");
    assert_eq!(vba::debug_state(&h.state().session)["immediate"][0]["result"]["ok"], true);
    h.state_mut().run("view.theme", json!({"mode":"dark"})).unwrap();
    h.run_steps(4);
    h.check_accessibility();
    capture(&mut h, "VBA-v20-Immediate-Dark.png");
    h.get_by_label("Breakpoints").click();
    h.run_steps(3);
    h.check_accessibility();
    capture(&mut h, "VBA-v20-Breakpoints-Dark.png");
    h.get_by_label("Run selected macro").click();
    for _ in 0..1000 {
        h.run_steps(2);
        if !h.state().session.vba.busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!h.state().session.vba.busy());
    let cell = |h: &Harness<'_, SheetApp>| h.state().session.active().unwrap().wb.sheets[0].value(gridcraft_engine::core::CellRef::new(0, 0));
    assert_eq!(cell(&h), gridcraft_engine::core::Value::Number(14.0));
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&h), gridcraft_engine::core::Value::Empty);
}

#[cfg(not(target_arch = "wasm32"))]
fn wait_debugger(h: &mut Harness<'_, SheetApp>) {
    for _ in 0..1000 {
        h.run_steps(2);
        if vba::debug_state(&h.state().session)["paused"] == true {
            h.run_steps(3);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("UI did not pause");
}
#[cfg(not(target_arch = "wasm32"))]
fn debugger_capture(h: &mut Harness<'_, SheetApp>, name: &str) {
    if let Some(dir) = std::env::var_os("GRIDCRAFT_DEBUGGER_SNAPSHOTS") {
        std::fs::create_dir_all(&dir).unwrap();
        h.state_mut().ui.language = Language::PtBr;
        h.run_steps(4);
        h.render().unwrap().save(std::path::Path::new(&dir).join(name)).unwrap();
        h.state_mut().ui.language = Language::En;
        h.run_steps(3);
    }
}
#[cfg(not(target_arch = "wasm32"))]
fn real_debugger_fault_inspection_retry_and_set_next_ui() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    session.execute("vba.saveModule",json!({"name":"Fault","source":"Sub Main()\nDim n As Long\nCall Divide(n)\nEnd Sub\nSub Divide(ByRef n As Long)\nDim answer As Double\nanswer=12/n\nRange(\"A1\").Value=answer\nEnd Sub"})).unwrap();
    session
        .execute("vba.saveModule", json!({"name":"Jump","source":"Sub Main()\nDim n As Long\nn=1\nn=99\nRange(\"A2\").Value=n\nEnd Sub"}))
        .unwrap();
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    let mut h = Harness::builder().with_size(egui::vec2(1440.0, 1000.0)).with_pixels_per_point(1.0).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            super::super::show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    let uid = h.state().session.active().unwrap().uid;
    let d = h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap();
    d.open("Fault", Kind::Standard, None).unwrap();
    d.macro_name = "Fault.Main".into();
    h.run_steps(3);
    h.get_by_label("Run selected macro").click();
    wait_debugger(&mut h);
    assert_eq!(vba::debug_state(&h.state().session)["snapshot"]["fault"]["number"], 11);
    h.check_accessibility();
    debugger_capture(&mut h, "VBA-v21-Fault.png");
    h.get_by_label("Immediate").click();
    h.run_steps(3);
    h.get_by_label("Immediate command").focus();
    h.input_mut().events.push(egui::Event::Text("n=3".into()));
    h.run_steps(3);
    h.get_by_label("Execute command").click();
    wait_debugger(&mut h);
    h.get_by_label("Retry failed statement").click();
    for _ in 0..1000 {
        h.run_steps(2);
        if !h.state().session.vba.busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let cell = |h: &Harness<'_, SheetApp>, row| h.state().session.active().unwrap().wb.sheets[0].value(gridcraft_engine::core::CellRef::new(row, 0));
    assert_eq!(cell(&h, 0), gridcraft_engine::core::Value::Number(4.));
    h.state_mut().run("edit.undo", json!({})).unwrap();
    let d = h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap();
    d.open("Jump", Kind::Standard, None).unwrap();
    d.macro_name = "Jump.Main".into();
    d.breakpoints.insert(("jump".into(), 5));
    d.debug_panel = 0;
    h.run_steps(4);
    h.get_by_label("Run selected macro").click();
    wait_debugger(&mut h);
    let d = h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap();
    d.active_mut().unwrap().caret = Some(super::debugger::line_start(&d.active().unwrap().source, 6));
    h.run_steps(4);
    h.get_by_label("Debug").click();
    h.run_steps(2);
    h.get_by_label("Set Next Statement").click();
    wait_debugger(&mut h);
    assert_eq!(vba::debug_state(&h.state().session)["snapshot"]["frames"][0]["line"], 6);
    assert_eq!(cell(&h, 1), gridcraft_engine::core::Value::Empty);
    h.state_mut().run("view.theme", json!({"mode":"dark"})).unwrap();
    h.run_steps(4);
    debugger_capture(&mut h, "VBA-v21-Set-Next-Dark.png");
    h.get_by_label("Run selected macro").click();
    for _ in 0..1000 {
        h.run_steps(2);
        if !h.state().session.vba.busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(cell(&h, 1), gridcraft_engine::core::Value::Number(1.));
}
#[cfg(not(target_arch = "wasm32"))]
fn real_debugger_pause_button_interrupts_cpu_loop() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    session.execute("vba.saveModule", json!({"name":"CPU","source":"Sub Main()\nDim done As Boolean\nDo While Not done\nLoop\nEnd Sub"})).unwrap();
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    let mut h = Harness::builder().with_size(egui::vec2(1440.0, 1000.0)).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            super::super::show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    let uid = h.state().session.active().unwrap().uid;
    let d = h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap();
    d.open("CPU", Kind::Standard, None).unwrap();
    d.macro_name = "CPU.Main".into();
    h.run_steps(3);
    h.get_by_label("Run selected macro").click();
    h.run_steps(4);
    h.get_by_label("Pause execution").click();
    wait_debugger(&mut h);
    assert_eq!(vba::debug_state(&h.state().session)["snapshot"]["reason"], "pause-request");
    h.check_accessibility();
    debugger_capture(&mut h, "VBA-v21-CPU-Pause.png");
    h.get_by_label("Stop").click();
    h.run_steps(4);
    assert!(!h.state().session.vba.busy());
}

#[cfg(not(target_arch = "wasm32"))]
fn real_editor_completion_mouse_keyboard_and_symbol_navigation() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    session.execute("vba.saveModule",json!({"name":"Customer","kind":"class","source":"Public Amount As Double\nPublic Sub Add(ByVal value As Double)\nAmount=Amount+value\nEnd Sub"})).unwrap();
    session
        .execute("vba.saveModule", json!({"name":"Entry","source":"Sub Main()\nDim client As Customer\nSet client=New Customer\nEnd Sub"}))
        .unwrap();
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    let mut h = Harness::builder().with_size(egui::vec2(1440.0, 1000.0)).with_pixels_per_point(1.0).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            super::super::show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    let uid = h.state().session.active().unwrap().uid;
    let source = "Sub Main()\nDim client As Customer\nSet client=New Customer\nclient.Am";
    let d = h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap();
    d.open("Entry", Kind::Standard, None).unwrap();
    let b = d.active_mut().unwrap();
    b.source = source.into();
    b.caret = Some(source.chars().count());
    h.run_steps(4);
    h.get_by_role_and_label(egui::Role::MultilineTextInput, "VBA source").focus();
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL,
    });
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&uid].active().unwrap().completion.open);
    h.check_accessibility();
    debugger_capture(&mut h, "VBA-v22-Completion.png");
    h.get_by_label("Complete Amount").click();
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source.ends_with("client.Amount"));
    let b = h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap().active_mut().unwrap();
    b.source.push_str("\nRange(\"A1\").va");
    b.caret = Some(b.source.chars().count());
    h.run_steps(4);
    h.get_by_role_and_label(egui::Role::MultilineTextInput, "VBA source").focus();
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL,
    });
    h.run_steps(4);
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source.ends_with(".Value"));
    h.get_by_label("Object Browser").click();
    h.run_steps(4);
    h.get_by_label("Search project symbols").focus();
    h.input_mut().events.push(egui::Event::Text("Customer".into()));
    h.run_steps(4);
    h.get_by_label("Browse Customer  Sub Add").click();
    h.run_steps(3);
    h.check_accessibility();
    h.state_mut().run("view.theme", json!({"mode":"dark"})).unwrap();
    h.run_steps(4);
    debugger_capture(&mut h, "VBA-v22-Object-Browser-Dark.png");
    h.get_by_label("Go to definition").click();
    h.run_steps(4);
    assert_eq!(h.state().vba_ui.editor.docs[&uid].active().unwrap().name, "Customer");
    assert_eq!(h.state().vba_ui.editor.docs[&uid].active().unwrap().position.0, 3);
    assert!(h.state().vba_ui.editor.docs[&uid].buffers.iter().any(|b| b.name == "Entry" && b.source.ends_with(".Value")));
}
#[cfg(not(target_arch = "wasm32"))]
fn real_editor_expanded_array_record_inspection() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    session.execute("vba.saveModule",json!({"name":"Inspect","source":"Public Type Data\nAmount As Long\nEnd Type\nSub Main()\nDim r As Data\nr.Amount=9\nDim a(1 To 2) As Long\na(1)=7\nStop\nEnd Sub"})).unwrap();
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    let mut h = Harness::builder().with_size(egui::vec2(1440.0, 1000.0)).with_pixels_per_point(1.0).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            super::super::show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    let uid = h.state().session.active().unwrap().uid;
    let d = h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap();
    d.open("Inspect", Kind::Standard, None).unwrap();
    d.macro_name = "Inspect.Main".into();
    h.run_steps(3);
    h.get_by_label("Run selected macro").click();
    wait_debugger(&mut h);
    h.state_mut().run("vba.debug", json!({"action":"inspect","previewDepth":2})).unwrap();
    wait_debugger(&mut h);
    assert_eq!(vba::debug_state(&h.state().session)["snapshot"]["previewDepth"], 2);
    h.check_accessibility();
    h.get_by_label("Inspect stored a").click();
    h.run_steps(3);
    h.get_by_label("Inspect stored r").click();
    h.run_steps(3);
    h.get_by_label("(1)  Long = 7");
    h.get_by_label("amount  Long = 9");
    debugger_capture(&mut h, "VBA-v22-Expanded-Inspection.png");
    h.get_by_label("Stop").click();
    h.run_steps(3);
    assert!(!h.state().session.vba.busy());
}

#[cfg(not(target_arch = "wasm32"))]
fn v24_editor_harness() -> Harness<'static, SheetApp> {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    session.execute("vba.saveModule",json!({"name":"Customer","kind":"class","source":"Public Amount As Double\nPublic Sub Add(ByVal amount As Double, Optional ByVal note As String)\nAmount=Amount+amount\nEnd Sub\nPublic Property Get NextCustomer() As Customer\nRange(\"Z1\").Value=999\nSet NextCustomer=Me\nEnd Property"})).unwrap();
    session.execute("vba.saveModule", json!({"name":"Entry","source":"Sub Main()\nDim client As Customer\nEnd Sub"})).unwrap();
    session.execute("vba.enable", json!({"enabled":false})).unwrap();
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    Harness::builder().with_size(egui::vec2(1440.0, 1000.0)).with_pixels_per_point(1.0).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            super::super::show(app, ui.ctx());
        },
        app,
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn v25_real_editor_reopens_saved_workbook_and_offers_drafts_without_enabling_macros() {
    struct Files(std::path::PathBuf);
    impl Drop for Files {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let files = Files(std::env::temp_dir().join(format!("gridcraft-v25-editor-{}", std::process::id())));
    std::fs::create_dir(&files.0).unwrap();
    let book = files.0.join("Original.xlsm");
    let backup = files.0.join("editor.json");
    let source = "Sub Main()\nDim total As Currency\ntotal=0.3@\nEnd Sub\n' não salvo";
    let point;
    {
        let mut h = v24_editor_harness();
        h.run_steps(4);
        h.state_mut().run("file.saveAs", json!({"path":book})).unwrap();
        h.state_mut().vba_ui.configure_recovery(backup.clone()).unwrap();
        v24_edit(&mut h, source);
        let uid = h.state().session.active().unwrap().uid;
        let d = h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap();
        // A non-executable procedure header must be pruned on restore.
        d.breakpoints.insert(("Entry".into(), 2));
        point = ("Customer".to_owned(), *d.modules.iter().find(|m| m.name == "Customer").unwrap().executable.first().unwrap());
        d.breakpoints.insert(point.clone());
        d.breakpoint_options.insert(point.clone(), BreakpointOptions { condition: "1=1".into(), hit_count: 2, enabled: true });
        d.watches = vec!["total".into()];
        let app = h.state_mut();
        app.vba_ui.flush_recovery(&app.session).unwrap();
    }
    // A new Session, a real XLSM reopen and a reloaded on-disk recovery file.
    let mut app = SheetApp::new(gridcraft_engine::Session::new(), Default::default());
    app.session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    app.open_path(book.to_str().unwrap());
    assert!(app.session.active().unwrap().wb.vba_project.is_some());
    assert_eq!(app.session.active().unwrap().path.as_deref(), book.to_str());
    // XLSM open shows the expected macros-kept/not-executed information dialog.
    // It does not indicate an open failure; clear it to exercise the recovery UI.
    app.message = None;
    app.vba_ui.configure_recovery(backup).unwrap();
    app.vba_ui.open = true;
    let mut h = Harness::builder().with_size(egui::vec2(1440., 1000.)).with_pixels_per_point(1.).wgpu().build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            super::super::show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(5);
    h.get_by_label("Recover editor session");
    assert!(!vba::enabled(&h.state().session));
    debugger_capture(&mut h, "VBA-v25-Recovery-Offer.png");
    h.get_by_label("Recover editor session").click();
    h.run_steps(5);
    let uid = h.state().session.active().unwrap().uid;
    let d = &h.state().vba_ui.editor.docs[&uid];
    assert_eq!(d.active().unwrap().source, source);
    assert!(d.active().unwrap().dirty());
    assert!(!d.active().unwrap().conflict);
    assert!(d.breakpoints.contains(&point));
    assert!(!d.breakpoints.contains(&("Entry".into(), 2)));
    assert_eq!(d.breakpoint_options[&point].hit_count, 2);
    assert_eq!(d.watches, vec!["total"]);
    assert!(d.pending_recovery.is_none());
    assert!(!vba::enabled(&h.state().session));
    assert_eq!(
        h.state().session.active().unwrap().wb.active().unwrap().value(gridcraft_engine::core::CellRef::parse("Z1").unwrap()),
        gridcraft_engine::core::Value::Empty
    );
    h.check_accessibility();
    debugger_capture(&mut h, "VBA-v25-Recovered-Draft.png");
}
#[cfg(not(target_arch = "wasm32"))]
fn v24_edit(h: &mut Harness<'_, SheetApp>, source: &str) {
    h.run_steps(4);
    let uid = h.state().session.active().unwrap().uid;
    let d = h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap();
    d.open("Entry", Kind::Standard, None).unwrap();
    let b = d.active_mut().unwrap();
    b.source = source.into();
    b.caret = Some(source.chars().count());
    h.run_steps(4);
    h.get_by_role_and_label(egui::Role::MultilineTextInput, "VBA source").focus();
    h.run_steps(4);
}
#[cfg(not(target_arch = "wasm32"))]
fn v24_key(h: &mut Harness<'_, SheetApp>, key: egui::Key, modifiers: egui::Modifiers) {
    h.input_mut().events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
    h.run_steps(4);
}
#[cfg(not(target_arch = "wasm32"))]
fn range_v28_real_editor_completion_and_named_across_help() {
    let mut h = v24_editor_harness();
    v24_edit(&mut h, "Sub Main()\nRange(\"A1\").Me");
    let uid = h.state().session.active().unwrap().uid;
    v24_key(&mut h, egui::Key::Space, egui::Modifiers::CTRL);
    h.get_by_label("Complete MergeArea").click();
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source.ends_with(".MergeArea"));
    v24_edit(&mut h, "Sub Main()\nRange(\"A1:B2\").Merge Across:=");
    assert_eq!(intelligence::active_parameter(h.state().vba_ui.editor.docs[&uid].active().unwrap()), Some("Across"));
    debugger_capture(&mut h, "VBA-v28-Merge-Across.png");
    assert!(!gridcraft_engine::vba::enabled(&h.state().session));
}

#[cfg(not(target_arch = "wasm32"))]
fn objects_v29_real_editor_find_completion_and_named_after_help() {
    let mut h = v24_editor_harness();
    v24_edit(&mut h, "Sub Main()\nRange(\"A1:B4\").Fi");
    let uid = h.state().session.active().unwrap().uid;
    v24_key(&mut h, egui::Key::Space, egui::Modifiers::CTRL);
    h.get_by_label("Complete Find").click();
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source.ends_with(".Find"));
    v24_edit(&mut h, "Sub Main()\nRange(\"A1:B4\").Find What:=\"Beta\", After:=");
    assert_eq!(intelligence::active_parameter(h.state().vba_ui.editor.docs[&uid].active().unwrap()), Some("After"));
    debugger_capture(&mut h, "VBA-v29-Find.png");
    assert!(!gridcraft_engine::vba::enabled(&h.state().session));
}
#[cfg(not(target_arch = "wasm32"))]
fn v24_real_parameter_help_tracks_named_arguments_and_escape_without_changing_source() {
    let mut h = v24_editor_harness();
    let source = "Sub Main()\nDim client As Customer\nclient.Add(1, ";
    v24_edit(&mut h, source);
    let uid = h.state().session.active().unwrap().uid;
    assert_eq!(intelligence::active_parameter(h.state().vba_ui.editor.docs[&uid].active().unwrap()), Some("note"));
    h.check_accessibility();
    debugger_capture(&mut h, "VBA-v24-Parameters.png");
    v24_key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(intelligence::active_parameter(h.state().vba_ui.editor.docs[&uid].active().unwrap()).is_none());
    assert_eq!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source, source);
    assert!(h.state().vba_ui.open);
    v24_key(&mut h, egui::Key::Space, egui::Modifiers { ctrl: true, shift: true, ..Default::default() });
    assert_eq!(intelligence::active_parameter(h.state().vba_ui.editor.docs[&uid].active().unwrap()), Some("note"));
    assert!(!h.state().vba_ui.editor.docs[&uid].active().unwrap().completion.open);
    v24_edit(&mut h, "Sub Main()\nx=Replace(\"a\", \"b\", Compare:=");
    assert_eq!(intelligence::active_parameter(h.state().vba_ui.editor.docs[&uid].active().unwrap()), Some("Compare"));
    h.state_mut().run("view.theme", json!({"mode":"dark"})).unwrap();
    h.run_steps(4);
    debugger_capture(&mut h, "VBA-v24-Named-Parameter-Dark.png");
    assert!(!gridcraft_engine::vba::enabled(&h.state().session));
}
#[cfg(not(target_arch = "wasm32"))]
fn v24_real_chained_and_with_completion_never_runs_a_property_getter() {
    let mut h = v24_editor_harness();
    v24_edit(&mut h, "Sub Main()\nDim client As Customer\nWith client\nWith .NextCustomer\n.Am");
    let uid = h.state().session.active().unwrap().uid;
    v24_key(&mut h, egui::Key::Space, egui::Modifiers::CTRL);
    assert!(h.state().vba_ui.editor.docs[&uid].active().unwrap().completion.open);
    debugger_capture(&mut h, "VBA-v24-With-Completion.png");
    h.get_by_label("Complete Amount").click();
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source.ends_with(".Amount"));
    let src = "Sub Main()\nApplication.Worksheets(\"Does not exist\").Range(\"A1\").Offset(1, 0).va";
    v24_edit(&mut h, src);
    v24_key(&mut h, egui::Key::Space, egui::Modifiers::CTRL);
    h.get_by_label("Complete Value").click();
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source.ends_with(".Value"));
    let value = h.state().session.active().unwrap().wb.active().unwrap().value(gridcraft_engine::core::CellRef::parse("Z1").unwrap());
    assert_eq!(value, gridcraft_engine::core::Value::Empty);
    assert!(!gridcraft_engine::vba::enabled(&h.state().session));
}

#[cfg(not(target_arch = "wasm32"))]
fn objects_v31_real_editor_completes_names_and_shows_refers_to_parameter() {
    let mut h = v24_editor_harness();
    v24_edit(&mut h, "Sub Main()\nThisWorkbook.Names(1).Re");
    let uid = h.state().session.active().unwrap().uid;
    v24_key(&mut h, egui::Key::Space, egui::Modifiers::CTRL);
    h.get_by_label("Complete RefersToRange").click();
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source.ends_with(".RefersToRange"));
    v24_edit(&mut h, "Sub Main()\nThisWorkbook.Names.Add Name:=\"Totals\", RefersTo:=");
    assert_eq!(intelligence::active_parameter(h.state().vba_ui.editor.docs[&uid].active().unwrap()), Some("RefersTo"));
    debugger_capture(&mut h, "VBA-v31-Names.png");
    assert!(!gridcraft_engine::vba::enabled(&h.state().session));
}
#[cfg(not(target_arch = "wasm32"))]
fn tables_v32_real_editor_completes_columns_and_shows_always_insert_parameter() {
    let mut h = v24_editor_harness();
    v24_edit(&mut h, "Sub Main()\nActiveSheet.ListObjects(1).ListColumns(2).Da");
    let uid = h.state().session.active().unwrap().uid;
    v24_key(&mut h, egui::Key::Space, egui::Modifiers::CTRL);
    h.get_by_label("Complete DataBodyRange").click();
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source.ends_with(".DataBodyRange"));
    v24_edit(&mut h, "Sub Main()\nActiveSheet.ListObjects(1).ListRows.Add AlwaysInsert:=");
    assert_eq!(intelligence::active_parameter(h.state().vba_ui.editor.docs[&uid].active().unwrap()), Some("AlwaysInsert"));
    debugger_capture(&mut h, "VBA-v32-Tables.png");
    assert!(!gridcraft_engine::vba::enabled(&h.state().session));
}

#[test]
fn v56_draft_navigation() {
    assert_eq!(
        view::draft_procedures("'Sub skip\r\nPrivate Sub Rodar()\r\nEnd Sub\r\nProperty Get Nome() As String"),
        vec![("Rodar".into(), 2), ("Nome".into(), 4)]
    );
}

#[cfg(not(target_arch = "wasm32"))]
fn sales_editor_completion_and_theme() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.active_mut().unwrap().title = "Vendas.xlsm".into();
    session.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").unwrap().into());
    session.execute("home.insertSheet", json!({"name":"Vendas"})).unwrap();
    session.execute("home.insertSheet", json!({"name":"Resumo"})).unwrap();
    let code = r#"Option Explicit

Public Sub AtualizarResumo()
    Dim vendas As Worksheet
    Dim resumo As Worksheet
    Dim total As Currency

    Set vendas = ThisWorkbook.Worksheets("Vendas")
    Set resumo = ThisWorkbook.Worksheets("Resumo")

    ' Somar os valores dos pedidos
    total = Application.Sum(vendas.Range("D2:D100"))

    ' Atualizar o painel
    resumo.Range("B4").Value = total
End Sub"#;
    for (name, source) in [("modEstoque", "Option Explicit"), ("modVendas", code)] {
        session.execute("vba.saveModule", json!({"name":name,"source":source})).unwrap();
    }
    let uid = session.active().unwrap().uid;
    let mut app = SheetApp::new(session, Default::default());
    app.vba_ui.open = true;
    app.ui.language = Language::PtBr;
    let mut setup = false;
    let mut h = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_pixels_per_point(1.0).wgpu().build_ui_state(
        move |ui, app: &mut SheetApp| {
            if !setup {
                SheetApp::setup_context_for_language(ui.ctx(), true, app.ui.language);
                setup = true;
            }
            app.logic(ui.ctx());
            crate::theme::apply(ui.ctx(), true);
            show(app, ui.ctx());
        },
        app,
    );
    h.run_steps(5);
    let d = h.state_mut().vba_ui.editor.docs.get_mut(&uid).unwrap();
    d.open("modEstoque", Kind::Standard, None).unwrap();
    d.open("modVendas", Kind::Standard, None).unwrap();
    d.macro_name = "AtualizarResumo".into();
    d.breakpoints.insert(("modvendas".into(), 13));
    let b = d.active_mut().unwrap();
    b.caret = Some(b.source.split_once("Value = total").unwrap().0.chars().count());
    b.source = b.source.replace("Value = total", "");
    b.completion.force = true;
    h.run_steps(6);
    if let Some(path) = std::env::var_os("GRIDCRAFT_EDITOR_PNG") {
        h.render().unwrap().save(path).unwrap();
    }
    h.get_by_label("Complete Value").click();
    h.run_steps(4);
    assert!(h.state().vba_ui.editor.docs[&uid].active().unwrap().source.contains(r#"resumo.Range("B4").Value"#));
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        events_v30_save_as_ui_flag_tracks_the_actual_picker => [],
        events_v30_quit_clean_workbook_respects_veto_and_retries => [],
        events_v30_save_veto_cannot_close_even_when_handler_marks_saved => [],
        real_interpreter_save_conflicts_and_sheet_bindings_survive_reordering => [],
        real_editor_navigation_save_run_and_preview => [],
        real_debugger_gutter_step_stack_resume_cancel_and_render => [],
        real_language_types_gosub_resume_debugger_preview_and_cells => [],
        real_events_interface_debugs_inside_handler_and_renders => [],
        import_binary_files_from_editor_then_click_native_pages_and_controls => ["GRIDCRAFT_TEST_FRM_FRX_DIR"],
        real_debugger_watch_immediate_condition_and_render => [],
        real_debugger_fault_inspection_retry_and_set_next_ui => [],
        real_debugger_pause_button_interrupts_cpu_loop => [],
        real_editor_completion_mouse_keyboard_and_symbol_navigation => [],
        real_editor_expanded_array_record_inspection => [],
        v25_real_editor_reopens_saved_workbook_and_offers_drafts_without_enabling_macros => [],
        range_v28_real_editor_completion_and_named_across_help => [],
        objects_v29_real_editor_find_completion_and_named_after_help => [],
        v24_real_parameter_help_tracks_named_arguments_and_escape_without_changing_source => [],
        v24_real_chained_and_with_completion_never_runs_a_property_getter => [],
        objects_v31_real_editor_completes_names_and_shows_refers_to_parameter => [],
        tables_v32_real_editor_completes_columns_and_shows_always_insert_parameter => [],
        sales_editor_completion_and_theme => [],
    );
}
