//! Icons on the sheet: the artwork, or the name of an icon that has none here.

use egui::Shape;
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

#[test]
fn an_icon_without_artwork_shows_its_name() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("insert.icons", json!({"at": "B3", "name": "line chart"})).unwrap();
    s.execute("insert.icons", json!({"at": "F3", "name": "tomorrow", "color": "#C00000"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    let shapes = &h.output().shapes;
    let label = |name: &str| {
        shapes.iter().find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == name => Some(t.pos),
            _ => None,
        })
    };
    assert_eq!(label("line chart"), None);
    let label = label("tomorrow").expect("the name of the icon");
    let red = egui::Color32::from_rgb(0xC0, 0, 0);
    assert!(shapes.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.fill == red && r.rect.contains(label))), "the name is on a rectangle");
}
