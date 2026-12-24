//! Original synthetic VBA print preview; no installed Office or printer is required.
use gridcraft_engine::Session;
use gridcraft_ui_egui::{Services, SheetApp};
use serde_json::json;
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let book = args.first().expect("XLSM path");
    let out = args.get(1).expect("PNG path");
    let mut s = Session::new();
    s.execute("file.open", json!({"path":book})).expect("open");
    let _ = s.take_ui_requests();
    let mut app = SheetApp::new(s, Services::default());
    app.run("vba.enable", json!({"enabled":true})).expect("consent for synthetic example");
    app.run("vba.run", json!({"name":"Objects40.Preview"})).expect("preview macro");
    app.after_engine();
    assert!(app.backstage.as_ref().is_some_and(|b| b.vba_print.is_some()));
    let mut h =
        egui_kittest::Harness::builder().with_size(egui::vec2(1100., 800.)).with_pixels_per_point(1.).with_max_steps(12).wgpu().build_ui_state(
            |ui, app: &mut SheetApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(14);
    h.render().expect("render").save(out).expect("PNG");
}
