use crate::support::{blank_harness, blank_session, harness};
use egui::{Event, Key, Modifiers, OutputCommand, PointerButton, Rect, Shape, accesskit::Role};
use egui_kittest::kittest::{NodeT, Queryable as _};
use gridcraft_ui_egui::{SheetApp, i18n::Language, theme};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn press_key(h: &mut Harness, key: Key, modifiers: Modifiers) {
    h.input_mut().events.extend([
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers },
        Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers },
    ]);
    h.run_steps(2);
}

fn open_fill_palette(h: &mut Harness) {
    for k in [Key::F10, Key::H, Key::H] {
        press_key(h, k, Modifiers::NONE);
    }
    h.run_steps(3);
}

fn add_recent_fill_color(h: &mut Harness, hex: &str) {
    open_fill_palette(h);
    h.get_by_label("More Colors…").click();
    h.run_steps(3);
    h.get_by_label("Hex").click();
    h.run_steps(2);
    press_key(h, Key::A, Modifiers::COMMAND);
    h.input_mut().events.push(Event::Text(hex.to_string()));
    h.run_steps(3);
    h.get_by_label("  OK  ").click();
    h.run_steps(4);
}

/// Drags across a selectable label's rectangle and issues Copy, returning any copied text.
fn drag_copy_text(h: &mut Harness, rect: Rect) -> Option<String> {
    let from = egui::pos2(rect.left() + 1.0, rect.center().y);
    let to = egui::pos2(rect.right() - 1.0, rect.center().y);
    h.input_mut().events.extend([
        Event::PointerMoved(from),
        Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
    ]);
    h.step();
    for i in 1..=6 {
        let t = i as f32 / 6.0;
        h.input_mut().events.push(Event::PointerMoved(from + (to - from) * t));
        h.step();
    }
    h.input_mut().events.push(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    h.input_mut().events.push(Event::Copy);
    h.step();
    h.output().platform_output.commands.iter().rev().find_map(|cmd| match cmd {
        OutputCommand::CopyText(text) if !text.is_empty() => Some(text.clone()),
        _ => None,
    })
}

#[test]
fn escape_after_hiding_a_statistic_returns_to_its_opener_or_zoom() {
    for (opener, toggle, hidden, target) in
        [("Average: 4, Copy", "Count", "Count: 3, Copy", "Average: 4, Copy"), ("Sum: 12, Copy", "Sum", "Sum: 12, Copy", "100%, Zoom")]
    {
        let mut session = blank_session();
        for (cell, input) in [("A1", "4"), ("A2", "-1"), ("A3", "9")] {
            session.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
        }
        session.execute("selection.set", json!({"range": "A1:A3"})).unwrap();
        let mut h = harness(session, 4);
        h.get_by_role_and_label(Role::Button, opener).focus();
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::SHIFT, Key::F10);
        h.run_steps(3);
        assert!(h.get_by_label("Average").is_focused());
        h.get_by_role_and_label(Role::CheckBox, toggle).focus();
        h.run_steps(2);
        h.key_press(Key::Space);
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::Button, hidden).is_none());
        assert!(h.get_by_role_and_label(Role::CheckBox, toggle).is_focused());
        h.key_press(Key::Escape);
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::CheckBox, toggle).is_none());
        assert!(h.get_by_role_and_label(Role::Button, target).is_focused());
    }
}

#[test]
fn a_mouse_opened_ribbon_picker_leaves_the_next_arrow_to_the_sheet() {
    for close in [Some(Key::Escape), Some(Key::Enter), None] {
        let mut h = blank_harness(4);
        h.state_mut().run("ui.ribbonTab", json!({"tab": "View"})).unwrap();
        h.run_steps(3);
        h.get_by_role_and_label(Role::ComboBox, "Display theme").click();
        h.run_steps(3);
        assert!(h.get_by_role_and_label(Role::ListBoxOption, "Light").is_focused());
        match close {
            Some(Key::Escape) => {
                h.key_press(Key::Escape);
                h.run_steps(3);
            }
            Some(Key::Enter) => {
                h.key_press(Key::ArrowDown);
                h.run_steps(2);
                assert!(h.get_by_role_and_label(Role::ListBoxOption, "Dark").is_focused());
                h.key_press(Key::Enter);
                h.run_steps(3);
            }
            Some(_) => unreachable!(),
            None => {
                h.get_by_role_and_label(Role::ListBoxOption, "Dark").click();
                h.run_steps(3);
            }
        }
        assert!(h.query_by_role(Role::ListBox).is_none());
        assert_eq!(h.state().ui.dark, close != Some(Key::Escape));
        assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "A1");
        h.key_press(Key::ArrowRight);
        h.run_steps(2);
        assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "B1");
    }
}

#[test]
fn a_focused_ribbon_picker_regains_focus_on_escape() {
    let mut h = blank_harness(4);
    h.state_mut().run("ui.ribbonTab", json!({"tab": "View"})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::ComboBox, "Display theme").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Light").is_focused());
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.query_by_role(Role::ListBox).is_none());
    assert!(h.get_by_role_and_label(Role::ComboBox, "Display theme").is_focused());

    // A mouse-opened picker inside a dialog still returns focus to its trigger on Escape.
    h.state_mut().open_dialog("newFormattingRule", json!({}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::ComboBox, "Format style").click();
    h.run_steps(3);
    assert!(h.query_by_role_and_label(Role::ListBoxOption, "2-Color Scale").is_some());
    assert_eq!(h.query_all_by_role(Role::ListBox).count(), 2);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.query_by_role_and_label(Role::ListBoxOption, "2-Color Scale").is_none());
    assert_eq!(h.query_all_by_role(Role::ListBox).count(), 1);
    assert!(h.get_by_role_and_label(Role::ComboBox, "Format style").is_focused());
}

#[test]
fn file_button_and_comment_link_paint_their_named_labels_in_style() {
    let mut h = blank_harness(4);
    h.state_mut().run("review.newComment", json!({"cell": "B2", "text": "Check this cell", "author": "Ada"})).unwrap();
    h.state_mut().run("review.showComments", json!({"on": true})).unwrap();
    h.run_steps(3);
    let painted = |role, label: &str| {
        let rect = h.get_by_role_and_label(role, label).rect();
        h.output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.job.text == label && rect.contains(t.galley.rect.translate(t.pos.to_vec2()).center()) => Some(t),
                _ => None,
            })
            .expect("painted text inside the named control")
    };
    let file = painted(Role::Button, "File");
    let format = &file.galley.job.sections[0].format;
    let color = file.override_text_color.unwrap_or(if format.color == egui::Color32::PLACEHOLDER { file.fallback_color } else { format.color });
    assert_eq!(color, theme::Tokens::get(&h.ctx).accent);
    assert_eq!(format.font_id.size, 13.5);
    let cell = painted(Role::Link, "B2");
    assert_eq!(cell.galley.job.sections[0].format.font_id.family, egui::FontFamily::Name(theme::UI_BOLD.into()));
}

#[test]
fn color_scale_number_field_keeps_small_digits_caps_huge_width_and_steps() {
    let mut h = blank_harness(4);
    h.state_mut().open_dialog("newFormattingRule", json!({}));
    h.run_steps(4);
    let set_stop0 = |h: &mut Harness, value: f64| {
        let d = h.state_mut().dialog.as_mut().unwrap();
        let stops = d.values.get_mut("stops").and_then(|v| v.as_array_mut()).unwrap();
        stops[0]["type"] = json!("num");
        stops[0]["value"] = json!(value);
        h.run_steps(4);
    };

    for (value, expected) in [(1e-17, "0.00000000000000001"), (1.9e-12, "0.0000000000019"), (1.2345e-11, "0.000000000012345")] {
        set_stop0(&mut h, value);
        let spin = h.query_all_by_role(Role::SpinButton).next().expect("color scale threshold SpinButton");
        assert_eq!(spin.value().as_deref(), Some(expected), "value={value}");
    }

    // ArrowUp steps a very small value cleanly.
    set_stop0(&mut h, 1e-17);
    let spin = h.query_all_by_role(Role::SpinButton).next().expect("1e-17 SpinButton");
    spin.focus();
    h.run_steps(2);
    h.key_press(Key::ArrowUp);
    h.run_steps(3);
    let stepped = h.state().dialog.as_ref().unwrap().values["stops"][0]["value"].as_f64().expect("stepped value");
    assert!(stepped > 1e-17, "ArrowUp steps 1e-17 upward, got {stepped}");

    // Huge magnitudes stay capped within the dialog instead of stretching 201 digits wide.
    set_stop0(&mut h, 1e200);
    let dialog_rect = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("newFormattingRule"))).expect("newFormattingRule rect");
    let huge_rect = h.query_all_by_role(Role::SpinButton).next().expect("1e200 SpinButton").rect();
    assert!(huge_rect.right() <= dialog_rect.right(), "1e200 field stays inside dialog: {huge_rect:?} vs {dialog_rect:?}");
    assert!(
        huge_rect.width() < dialog_rect.width() / 2.0,
        "1e200 field width is capped instead of expanding to 201 digits: {huge_rect:?} in {dialog_rect:?}"
    );
}

#[test]
fn recent_color_swatches_participate_in_arrow_navigation_and_expose_hex_buttons() {
    let mut h = blank_harness(4);
    add_recent_fill_color(&mut h, "#12AB34");
    add_recent_fill_color(&mut h, "#56CD78");
    // Newest first: col 0 = #56CD78, col 1 = #12AB34.
    open_fill_palette(&mut h);

    assert!(h.query_by_role_and_label(Role::Button, "#56CD78").is_some(), "recent swatch exposes Button role and hex label");
    assert!(h.query_by_role_and_label(Role::Button, "#12AB34").is_some(), "second recent swatch exposes Button role and hex label");

    // Tabbing off the last Standard Color swatch reaches the first Recent Color swatch, and
    // ArrowRight moves within the shorter Recent Colors row rather than jumping back to row 0.
    h.get_by_role_and_label(Role::Button, "#7030A0").focus();
    h.run_steps(2);
    press_key(&mut h, Key::Tab, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "#56CD78").is_focused(), "Tab from last standard swatch reaches first recent swatch");

    // Right moves across the shorter Recent Colors row and wraps within its length.
    press_key(&mut h, Key::ArrowRight, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "#12AB34").is_focused(), "ArrowRight moves to second recent swatch");
    press_key(&mut h, Key::ArrowRight, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "#56CD78").is_focused(), "ArrowRight wraps across the shorter recent row");
    press_key(&mut h, Key::ArrowLeft, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "#12AB34").is_focused(), "ArrowLeft wraps to the end of the shorter recent row");

    // Up moves from Recent col 1 to Standard col 1 (#FF0000); moving to col 5 and pressing Down
    // clamps back to the last recent swatch (col 1 = #12AB34).
    press_key(&mut h, Key::ArrowUp, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "#FF0000").is_focused(), "ArrowUp leaves recent row into Standard Colors col 1");
    for _ in 0..4 {
        press_key(&mut h, Key::ArrowRight, Modifiers::NONE);
    }
    assert!(h.get_by_role_and_label(Role::Button, "#00B050").is_focused(), "Standard Colors col 5 focused");
    press_key(&mut h, Key::ArrowDown, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "#12AB34").is_focused(), "ArrowDown clamps onto the shorter recent row");

    press_key(&mut h, Key::Enter, Modifiers::NONE);
    h.run_steps(2);
    assert_eq!(h.state().grid.last_fill, "#12AB34", "Enter applies the focused recent swatch");
}

#[test]
fn color_palette_pointer_move_updates_focus_without_breaking_arrows() {
    let mut h = blank_harness(4);
    open_fill_palette(&mut h);
    press_key(&mut h, Key::ArrowDown, Modifiers::NONE);
    assert!(!h.get_by_role_and_label(Role::Button, "#FFC000").is_focused());

    // Moving the pointer onto a swatch moves focus there so the outline matches what a click applies.
    let target_pos = h.get_by_role_and_label(Role::Button, "#FFC000").rect().center();
    h.input_mut().events.push(Event::PointerMoved(target_pos));
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::Button, "#FFC000").is_focused(), "pointer move focuses the hovered swatch");
    let orange = theme::Tokens::get(&h.ctx).cat(theme::Cat::Orange);
    let outlined = |h: &Harness| {
        h.output()
            .shapes
            .iter()
            .filter(|s| matches!(&s.shape, Shape::Rect(r) if r.stroke.color == orange && r.fill == egui::Color32::TRANSPARENT))
            .count()
    };
    assert_eq!(outlined(&h), 1, "only the hovered/focused swatch carries the focus outline");

    // Resting pointer does not steal focus back when arrow keys move on.
    press_key(&mut h, Key::ArrowRight, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "#FFFF00").is_focused(), "ArrowRight moves past the resting pointer");
    assert!(!h.get_by_role_and_label(Role::Button, "#FFC000").is_focused());

    // Moving the pointer again moves focus to the newly hovered swatch.
    let next_pos = h.get_by_role_and_label(Role::Button, "#00B050").rect().center();
    h.input_mut().events.push(Event::PointerMoved(next_pos));
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::Button, "#00B050").is_focused(), "subsequent pointer move updates focus again");

    // In an inline palette (Format Cells › Font), hovering a swatch while another control holds
    // focus does not steal keyboard focus away from that control.
    press_key(&mut h, Key::Escape, Modifiers::NONE);
    h.state_mut().open_dialog("formatCells", json!({"tab": "Font"}));
    h.run_steps(4);
    let size_spin = h.get_by_role_and_label(Role::SpinButton, "Size");
    size_spin.focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::SpinButton, "Size").is_focused());
    let inline_swatch = h.get_by_role_and_label(Role::Button, "#FFC000").rect().center();
    h.input_mut().events.push(Event::PointerMoved(inline_swatch));
    h.run_steps(3);
    assert!(
        h.get_by_role_and_label(Role::SpinButton, "Size").is_focused(),
        "hovering an inline palette swatch must not steal focus from the Size box"
    );
}

#[test]
fn values_formulas_solver_results_and_about_version_are_selectable_and_copyable() {
    // 1. Watch Window value & formula
    let mut session = blank_session();
    session.execute("cell.set", json!({"cell": "A1", "input": "=20+22"})).unwrap();
    session.execute("formulas.watchWindow", json!({"add": "Sheet1!A1"})).unwrap();
    let mut h = harness(session, 4);
    h.state_mut().grid.pane = Some("watch".into());
    h.run_steps(4);
    let watch_label = |h: &Harness, text: &str| {
        let heading = h.get_by_role_and_label(Role::Label, "Watch Window");
        let pane = std::iter::successors(heading.parent(), NodeT::parent)
            .find(|node| node.accesskit_node().role() == Role::Pane)
            .expect("Watch Window task pane");
        pane.get_by(|n| n.role() == Role::Label && n.value().as_deref() == Some(text)).rect()
    };
    let label_in = |h: &Harness, container: Rect, text: &str| {
        h.query_all_by(|n| n.role() == Role::Label && n.value().as_deref() == Some(text))
            .filter_map(|n| {
                let b = n.accesskit_node().bounding_box()?;
                let r = Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
                container.contains_rect(r).then_some(r)
            })
            .next()
            .unwrap_or_else(|| panic!("selectable label {text:?} inside {container:?}"))
    };
    let cell_rect = watch_label(&h, "Sheet1!A1");
    let copied_cell = drag_copy_text(&mut h, cell_rect).expect("Watch Window cell address is copyable");
    assert!("Sheet1!A1".contains(&copied_cell), "copied Watch Window cell: {copied_cell:?}");
    let val_rect = watch_label(&h, "42");
    let copied_val = drag_copy_text(&mut h, val_rect).expect("Watch Window value is copyable");
    assert!(copied_val.contains("42"), "copied Watch Window value: {copied_val:?}");
    let formula_rect = watch_label(&h, "=20+22");
    let copied_formula = drag_copy_text(&mut h, formula_rect).expect("Watch Window formula is copyable");
    assert!("=20+22".contains(&copied_formula), "copied Watch Window formula: {copied_formula:?}");

    // 1b. Format Chart series name
    h.state_mut().session.execute("range.setValues", json!({"range": "B1", "values": [["Quarter", "Revenue"], ["Q1", 10], ["Q2", 20]]})).unwrap();
    h.state_mut().session.execute("selection.set", json!({"range": "B1:C3"})).unwrap();
    let chart_id = h.state_mut().session.execute("insert.chart", json!({"type": "column"})).unwrap()["chart"].as_u64().unwrap() as u32;
    h.state_mut().select_object_id(Some(chart_id));
    h.state_mut().grid.pane = Some("formatChart".into());
    h.run_steps(4);
    h.get_by_label("Series").click();
    h.run_steps(3);
    let series_rect = {
        let heading = h.get_by_role_and_label(Role::Label, "Format Chart Area");
        let pane = std::iter::successors(heading.parent(), NodeT::parent)
            .find(|node| node.accesskit_node().role() == Role::Pane)
            .expect("Format Chart Area task pane");
        pane.get_by(|n| n.role() == Role::Label && n.value().as_deref() == Some("Revenue")).rect()
    };
    let copied_series = drag_copy_text(&mut h, series_rect).expect("Format Chart series name is copyable");
    assert!("Revenue".contains(&copied_series), "copied Format Chart series name: {copied_series:?}");

    // 2. Name Manager Value & Refers To
    h.state_mut().grid.pane = None;
    h.state_mut().run("formulas.defineName", json!({"name": "TotalRate", "refersTo": "=Sheet1!$A$1"})).unwrap();
    let nm_list = h.state_mut().session.run("formulas.nameManager", json!({})).unwrap();
    let nm_expected_val: String = nm_list[0].get("value").map(ToString::to_string).unwrap_or_default().chars().take(30).collect();
    assert!(!nm_expected_val.is_empty());
    h.state_mut().open_dialog("nameManager", json!({}));
    h.run_steps(4);
    let nm_rect = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("nameManager"))).expect("nameManager rect");
    let nm_val = label_in(&h, nm_rect, &nm_expected_val);
    let copied_nm_val = drag_copy_text(&mut h, nm_val).expect("Name Manager Value is copyable");
    assert!(nm_expected_val.contains(&copied_nm_val), "Name Manager Value: {copied_nm_val:?} vs {nm_expected_val:?}");
    let nm_ref = label_in(&h, nm_rect, "=Sheet1!$A$1");
    let copied_nm_ref = drag_copy_text(&mut h, nm_ref).expect("Name Manager Refers To is copyable");
    assert!("=Sheet1!$A$1".contains(&copied_nm_ref), "Name Manager Refers To: {copied_nm_ref:?}");

    // 3. Solver Results message
    let result_msg = "Solver found a solution. All constraints and optimality conditions are satisfied.";
    h.state_mut().open_dialog("solverResults", json!({"message": result_msg, "changed": false}));
    h.run_steps(4);
    let sr_rect = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("solverResults"))).expect("solverResults rect");
    let solver_rect = label_in(&h, sr_rect, result_msg);
    let copied_solver = drag_copy_text(&mut h, solver_rect).expect("Solver Results message is copyable");
    assert!(result_msg.contains(&copied_solver), "copied Solver message: {copied_solver:?}");

    // 4. About version line (and commit line when present)
    h.state_mut().open_dialog("about", json!({}));
    h.run_steps(4);
    let about_win = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("about"))).expect("about rect");
    let version_text = format!("Version {}", gridcraft_ui_egui::channel::version());
    let about_rect = label_in(&h, about_win, &version_text);
    let copied_version = drag_copy_text(&mut h, about_rect).expect("About version line is copyable");
    assert!(version_text.contains(&copied_version), "copied About version: {copied_version:?}");
    if let Some(commit) = gridcraft_ui_egui::channel::commit() {
        let commit_text = format!("Built from {commit}");
        let commit_rect = label_in(&h, about_win, &commit_text);
        assert!(drag_copy_text(&mut h, commit_rect).is_some(), "About commit line is copyable");
    }

    // 5. Backstage Info Location and Account Version remain selectable/copyable
    h.state_mut().dialog = None;
    h.state_mut().open_backstage(gridcraft_ui_egui::backstage::Page::Info);
    h.run_steps(4);
    let loc_label_y = h.get_by_role_and_label(Role::Label, "Location").rect().center().y;
    let loc_rect = h
        .query_all_by(|n| n.role() == Role::Label && n.value().as_deref() == Some("Not saved yet"))
        .find(|n| (n.rect().center().y - loc_label_y).abs() < 12.0)
        .expect("Backstage Info Location value")
        .rect();
    let copied_loc = drag_copy_text(&mut h, loc_rect).expect("Backstage Info Location is copyable");
    assert!("Not saved yet".contains(&copied_loc), "Backstage Info Location: {copied_loc:?}");
    h.state_mut().open_backstage(gridcraft_ui_egui::backstage::Page::Account);
    h.run_steps(4);
    let ver = gridcraft_ui_egui::channel::version();
    let acc_ver_rect = h.get_by(|n| n.role() == Role::Label && n.value().as_deref() == Some(ver)).rect();
    let copied_acc_ver = drag_copy_text(&mut h, acc_ver_rect).expect("Backstage Account Version is copyable");
    assert!(ver.contains(&copied_acc_ver), "Backstage Account Version: {copied_acc_ver:?}");
}

#[test]
fn format_control_name_and_solver_goal_group_match_their_visible_labels() {
    let mut session = blank_session();
    let ctrl = session.execute("insert.button", json!({"at": "B2", "text": "Run"})).unwrap()["control"].as_u64().unwrap() as u32;
    let mut h = harness(session, 4);
    let placeholder = h.state().session.active().unwrap().wb.active().unwrap().controls.iter().find(|c| c.id == ctrl).unwrap().display_name();

    // Format Control Name box uses "Name:", not its default control-name placeholder.
    h.state_mut().open_dialog("formatControl", json!({"id": ctrl}));
    h.run_steps(4);
    assert!(h.query_by_role_and_label(Role::TextInput, "Name:").is_some(), "Format Control Name box is named 'Name:'");
    assert!(
        h.query_by_role_and_label(Role::TextInput, placeholder.as_str()).is_none(),
        "Format Control Name box must not be named after its placeholder {placeholder:?}"
    );
    h.state_mut().run("app.language.set", json!({"language": Language::It.code()})).unwrap();
    h.run_steps(3);
    assert!(
        h.query_by_role_and_label(Role::TextInput, Language::It.tr("Name:")).is_some(),
        "translated Format Control Name box matches its translated visible label"
    );

    // Assign Action Command search box uses "Command:", matching its visible label.
    h.state_mut().run("app.language.set", json!({"language": Language::En.code()})).unwrap();
    h.state_mut().open_dialog("assignAction", json!({"id": ctrl}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::RadioButton, "Run a command").click();
    h.run_steps(3);
    assert!(h.query_by_role_and_label(Role::TextInput, "Command:").is_some(), "Assign Action command box is named 'Command:'");

    // Solver's Max / Min / Value Of radio group is named "To:", not "Set Objective".
    h.state_mut().open_dialog("solver", json!({}));
    h.run_steps(4);
    let to_group = h.query_all_by(|n| matches!(n.role(), Role::RadioGroup | Role::Group) && n.label().as_deref() == Some("To:")).next();
    assert!(to_group.is_some(), "Solver goal radio group is named 'To:'");
    let wrong_group = h.query_all_by(|n| matches!(n.role(), Role::RadioGroup | Role::Group) && n.label().as_deref() == Some("Set Objective")).next();
    assert!(wrong_group.is_none(), "Solver goal radio group must not be named 'Set Objective'");
}

#[test]
fn the_formula_result_in_function_arguments_can_be_copied() {
    let mut h = blank_harness(4);
    h.state_mut().open_dialog("functionArguments", json!({"name": "SUM"}));
    h.state_mut().dialog.as_mut().unwrap().values.insert("args".into(), json!(["40", "2"]));
    h.run_steps(4);
    let result = "Formula result = 42";
    let rect = h.get_by(|n| n.role() == Role::Label && n.value().as_deref() == Some(result)).rect();
    assert_eq!(drag_copy_text(&mut h, rect).as_deref(), Some(result));
}

#[test]
fn messages_results_and_descriptions_are_selectable_and_copyable() {
    let label_in = |h: &Harness, container: Rect, needle: &str| {
        h.query_all_by(|n| n.role() == Role::Label && n.value().as_deref().is_some_and(|v| v.contains(needle)))
            .filter_map(|n| {
                let b = n.accesskit_node().bounding_box()?;
                let r = Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
                container.contains_rect(r).then_some(r)
            })
            .next()
            .unwrap_or_else(|| panic!("selectable label containing {needle:?} inside {container:?}"))
    };

    // 1. Macro Options shortcut conflict error & Record Macro problem line
    let mut h = blank_harness(4);
    h.state_mut().run("macro.save", json!({"macro": {"name": "Alpha", "shortcut": "a", "steps": []}})).unwrap();
    h.state_mut().run("macro.save", json!({"macro": {"name": "Beta", "steps": []}})).unwrap();
    h.state_mut().open_dialog("macros", json!({"name": "Beta"}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Options…").click();
    h.run_steps(3);
    h.state_mut().dialog.as_mut().unwrap().values.insert("shortcut".into(), json!("a"));
    h.run_steps(3);
    let macros_win = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("macros"))).expect("macros rect");
    let conflict_rect = label_in(&h, macros_win, "Alpha");
    assert!(drag_copy_text(&mut h, conflict_rect).is_some_and(|s| s.contains("Alpha")));

    h.state_mut().open_dialog("recordMacro", json!({}));
    h.run_steps(3);
    h.state_mut().dialog.as_mut().unwrap().values.insert("name".into(), json!("Alpha"));
    h.run_steps(3);
    let rec_win = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("recordMacro"))).expect("recordMacro rect");
    let prob_rect = label_in(&h, rec_win, "already");
    assert!(drag_copy_text(&mut h, prob_rect).is_some_and(|s| s.contains("already")));

    // 2. Solver Load/Save Model note
    h.state_mut().open_dialog("solver", json!({}));
    h.run_steps(3);
    let solver_note = "Could not load Solver model from Z99.";
    h.state_mut().dialog.as_mut().unwrap().values.insert("modelNote".into(), json!(solver_note));
    h.run_steps(3);
    let solver_win = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("solver"))).expect("solver rect");
    let note_rect = label_in(&h, solver_win, solver_note);
    assert!(drag_copy_text(&mut h, note_rect).is_some_and(|s| solver_note.contains(&s)));

    // 3. Format Cells Number tab Sample value
    h.state_mut().dialog = None;
    h.state_mut().run("cell.set", json!({"cell": "A1", "input": "1234.5"})).unwrap();
    h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
    h.run_steps(4);
    let fc_win = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("formatCells"))).expect("formatCells rect");
    let sample_rect = label_in(&h, fc_win, "1234.5");
    assert!(drag_copy_text(&mut h, sample_rect).is_some_and(|s| s.contains("1234.5")));

    // 4. Insert Function signature and description
    h.state_mut().open_dialog("insertFunction", json!({}));
    h.run_steps(4);
    h.state_mut().dialog.as_mut().unwrap().search = "SUMPRODUCT".into();
    h.run_steps(4);
    let if_win = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("insertFunction"))).expect("insertFunction rect");
    let sig_rect = label_in(&h, if_win, "SUMPRODUCT(");
    assert!(drag_copy_text(&mut h, sig_rect).is_some_and(|s| s.contains("SUMPRODUCT")));
    let desc_rect = label_in(&h, if_win, "products");
    assert!(drag_copy_text(&mut h, desc_rect).is_some_and(|s| s.contains("products")));

    // 5. Manage Rules ranges line
    h.state_mut().run("home.conditionalFormat", json!({"range": "A1:B5", "rule": {"cellIs": {"op": "gt", "value": 10}}})).unwrap();
    h.state_mut().open_dialog("manageRules", json!({}));
    h.run_steps(4);
    let mr_win = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("manageRules"))).expect("manageRules rect");
    let rule_rect = label_in(&h, mr_win, "A1:B5");
    assert!(drag_copy_text(&mut h, rule_rect).is_some_and(|s| s.contains("A1:B5")));

    // 6. Macro Editor paused "Changed so far" line
    h.state_mut()
        .run(
            "macro.save",
            json!({"macro": {"name": "WriteA2", "output": {"onConflict": "overwrite"}, "steps": [{"command": "cell.set", "params": {"cell": "A2", "input": "9"}}]}}),
        )
        .unwrap();
    h.state_mut().open_dialog("macroEditor", json!({"macro": "WriteA2", "debug": true}));
    h.run_steps(4);
    let changed_rect = h.get_by(|n| n.role() == Role::Label && n.value().as_deref().is_some_and(|v| v.contains("Changed so far:"))).rect();
    assert!(drag_copy_text(&mut h, changed_rect).is_some_and(|s| s.contains("Changed so far")));

    // 7. Save Loss dialog message list
    h.state_mut().dialog = None;
    h.state_mut().macros.editor = None;
    h.state_mut().session.macro_debug = None;
    h.state_mut().services.download = Some(Box::new(|_, _| {}));
    h.state_mut().run("pageLayout.pageSetup", json!({"excluded": true})).unwrap();
    h.state_mut().run_or_alert("file.saveAs", json!({}));
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveLoss"));
    let loss_win = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("saveLoss"))).expect("saveLoss rect");
    let loss_rect = label_in(&h, loss_win, "print");
    assert!(drag_copy_text(&mut h, loss_rect).is_some());

    // 8. Print backstage feedback / error line
    h.state_mut().dialog = None;
    h.state_mut().printing.message = Some(gridcraft_ui_egui::printing::Feedback::Failed("printer is offline".into()));
    h.state_mut().open_backstage(gridcraft_ui_egui::backstage::Page::Print);
    h.run_steps(4);
    let print_err_rect = h.get_by(|n| n.role() == Role::Label && n.value().as_deref().is_some_and(|v| v.contains("printer is offline"))).rect();
    assert!(drag_copy_text(&mut h, print_err_rect).is_some_and(|s| s.contains("printer is offline")));

    // 9. Form control question prompt text
    let mut h = blank_harness(4);
    let prompt = "Run Alpha on Sheet1!A1:B2?";
    h.state_mut().open_dialog("controlQuestion", json!({"text": prompt, "choices": [["Run", {}]]}));
    h.run_steps(4);
    let q_win = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("controlQuestion"))).expect("controlQuestion rect");
    let q_rect = label_in(&h, q_win, prompt);
    assert!(drag_copy_text(&mut h, q_rect).is_some_and(|s| s.contains("Alpha")));
}
