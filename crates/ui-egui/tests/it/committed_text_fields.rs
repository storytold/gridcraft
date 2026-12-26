//! Text fields over workbook values (chart titles, table name) keep what the user types until they commit it.

use egui::{Event, Key, Modifiers, accesskit::Role};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::{SheetApp, control};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness(session: Session) -> Harness {
    crate::support::harness(session, 4)
}

fn session() -> Session {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["Name", "Qty"], ["a", 1], ["b", 2]]})).unwrap();
    session
}

/// Clicks the field, replaces its text with `text` and presses Enter.
fn retype(h: &mut Harness, field: egui::Rect, text: &str) {
    h.input_mut().events.push(Event::PointerMoved(field.center()));
    h.run_steps(1);
    h.get_all_by_role(Role::TextInput).find(|n| n.rect() == field).unwrap().click();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    // One keystroke per frame, as a person types: each must survive the next frame.
    for c in text.chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
        h.run_steps(2);
    }
    h.key_press(Key::Enter);
    h.run_steps(2);
}

/// Opens the title section of the Format Chart pane for chart `id` and returns its text field.
fn title_field(h: &mut Harness, id: u32) -> egui::Rect {
    h.state_mut().select_object_id(Some(id));
    h.state_mut().grid.pane = Some("formatChart".into());
    h.run_steps(2);
    h.get_by_role_and_label(Role::DisclosureTriangle, "Chart Title").click();
    h.run_steps(2);
    // The pane sits on the right; the formula bar and name box are further left.
    h.get_all_by_role(Role::TextInput).map(|n| n.rect()).find(|r| r.left() > 850.0).unwrap()
}

fn chart_title(h: &Harness, id: u32) -> Option<String> {
    h.state().session.active().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().title.clone()
}

#[test]
/// Editing the Format Chart title field sets the chart title.
fn typing_a_chart_title_in_format_chart_area_sets_it() {
    let mut session = session();
    session.execute("selection.set", json!({"range": "A1:B3"})).unwrap();
    let chart = session.execute("insert.chart", json!({"type": "column", "at": "D3"})).unwrap();
    let id = chart["chart"].as_u64().unwrap() as u32;
    let mut h = harness(session);
    let field = title_field(&mut h, id);
    retype(&mut h, field, "Sales");
    assert_eq!(chart_title(&h, id).as_deref(), Some("Sales"));
}

/// A chart of the one series Qty with an automatic title, and the pane's field for that title.
fn automatic_title() -> (Harness, u32, egui::Rect) {
    let mut session = session();
    let chart = session.execute("insert.chart", json!({"range": "A1:B3", "type": "column", "at": "D3"})).unwrap();
    let id = chart["chart"].as_u64().unwrap() as u32;
    session.execute("chart.set", json!({"chart": id, "title": null})).unwrap();
    let mut h = harness(session);
    let field = title_field(&mut h, id);
    (h, id, field)
}

fn field_text(h: &Harness, field: egui::Rect) -> Option<String> {
    h.get_all_by_role(Role::TextInput).find(|n| n.rect() == field).unwrap().value()
}

#[test]
/// The field holds the title that the chart shows; pressing Enter in it without an edit sets nothing.
fn an_automatic_chart_title_left_unedited_stays_automatic() {
    let (mut h, id, field) = automatic_title();
    assert_eq!(field_text(&h, field).as_deref(), Some("Qty"), "the name of the only series");
    retype(&mut h, field, "");
    assert_eq!(chart_title(&h, id), None);
}

#[test]
/// A focused field follows the workbook until the user edits it, and then keeps what they typed.
fn a_focused_chart_title_follows_the_workbook_until_it_is_edited() {
    let (mut h, id, field) = automatic_title();
    // Makes the title automatic and clicks the field. Each step types its text (`\u{8}` is Backspace), then renames the
    // series through its cell. Then presses Enter: what the field showed before Enter, and the title that is set after it.
    let mut rename_while_focused = |steps: &[(&str, &str)]| {
        h.state_mut().session.execute("chart.set", json!({"chart": id, "title": null})).unwrap();
        h.run_steps(2);
        h.get_all_by_role(Role::TextInput).find(|n| n.rect() == field).unwrap().click();
        h.run_steps(2);
        for (text, name) in steps {
            for c in text.chars() {
                match c {
                    '\u{8}' => h.key_press(Key::Backspace),
                    c => h.input_mut().events.push(Event::Text(c.into())),
                }
                h.run_steps(2);
            }
            let ctx = h.ctx.clone();
            control::handle(h.state_mut(), &ctx, "cell.set", &json!({"cell": "B1", "input": name}));
            h.run_steps(2);
        }
        let shown = field_text(&h, field);
        h.key_press(Key::Enter);
        h.run_steps(2);
        (shown, chart_title(&h, id))
    };
    assert_eq!(rename_while_focused(&[("", "Units")]), (Some("Units".into()), None));
    // Typed and taken back: not an edit.
    assert_eq!(rename_while_focused(&[("x\u{8}", "Crates")]), (Some("Crates".into()), None));
    // The series has the typed name for a moment: still an edit, whether the rename or the last key made them equal.
    assert_eq!(rename_while_focused(&[("!", "Crates!"), ("", "Boxes")]), (Some("Crates!".into()), Some("Crates!".into())));
    assert_eq!(rename_while_focused(&[("!", "Boxes!!"), ("!", "Units")]), (Some("Boxes!!".into()), Some("Boxes!!".into())));
    // The same with the name that the edit began with, typed again after a rename.
    assert_eq!(rename_while_focused(&[("x", "Crates"), ("\u{8}", "Units"), ("", "Boxes")]), (Some("Units".into()), Some("Units".into())));
}

#[test]
fn typing_a_table_name_on_the_table_design_tab_renames_the_table() {
    let mut session = session();
    session.execute("insert.table", json!({"range": "A1:B3", "header": true})).unwrap();
    session.execute("selection.set", json!({"range": "A2"})).unwrap();
    let mut h = harness(session);
    h.state_mut().ui.ribbon_tab = "Table Design".into();
    h.run_steps(2);
    let label = h.get_by_label("Table Name:").rect();
    let below_label = |r: &egui::Rect| r.top() >= label.bottom() - 2.0 && (r.left() - label.left()).abs() < 20.0;
    let field = h.get_all_by_role(Role::TextInput).map(|n| n.rect()).find(below_label).unwrap();
    retype(&mut h, field, "Sales");
    let name = h.state().session.active().unwrap().wb.active().unwrap().tables[0].name.clone();
    assert_eq!(name, "Sales");
}
