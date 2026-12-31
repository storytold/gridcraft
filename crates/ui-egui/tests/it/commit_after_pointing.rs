//! A formula started on one sheet and pointed at another sheet lands on the sheet it started on.

use egui::{Event, Key, Modifiers, PointerButton, Shape, vec2};
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, RangeRef, Value};
use gridcraft_ui_egui::{SheetApp, grid::Geo, theme::Tokens};
use serde_json::json;

use crate::common::Harness;

/// Two sheets, `range` selected on the first, and `=1+2` typed there; then pointing moves to the second sheet.
fn pointing_on_second_sheet(range: &str) -> egui_kittest::Harness<'static, SheetApp> {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("home.insertSheet", json!({})).unwrap();
    session.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    session.execute("selection.set", json!({"range": range})).unwrap();
    let mut h = crate::common::builder().with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h.state_mut().begin_edit(Some("=1+2".into()), false);
    h.run_steps(2);
    // Pointing moves to the other sheet without finishing the edit.
    h.state_mut().session.execute("sheet.activate", json!({"sheet": 1})).unwrap();
    h
}

#[test]
fn commit_after_pointing_on_another_sheet_writes_to_the_origin_sheet() {
    let mut h = pointing_on_second_sheet("F8");
    assert!(h.state_mut().commit_edit(0, 0, false, false));
    let at = CellRef::parse("F8").unwrap();
    let wb = &h.state().session.active().unwrap().wb;
    assert_eq!(wb.active_sheet(), 0, "the origin sheet is shown again");
    assert!(wb.sheet(0).unwrap().cell(at).is_some_and(|c| c.formula.is_some()), "formula written on the origin sheet");
    assert!(wb.sheet(1).unwrap().cell(at).is_none(), "the pointed-at sheet is untouched");
}

#[test]
fn ctrl_enter_after_pointing_on_another_sheet_fills_the_origin_selection() {
    let mut h = pointing_on_second_sheet("B2:C3");
    assert!(h.state_mut().commit_edit(0, 0, false, true));
    let wb = &h.state().session.active().unwrap().wb;
    assert_eq!(wb.active_sheet(), 0, "the origin sheet is shown again");
    for a1 in ["B2", "C2", "B3", "C3"] {
        let at = CellRef::parse(a1).unwrap();
        assert!(wb.sheet(0).unwrap().cell(at).is_some_and(|c| c.formula.is_some()), "{a1} filled on the origin sheet");
        assert!(wb.sheet(1).unwrap().cell(at).is_none(), "{a1} on the pointed-at sheet is untouched");
    }
    assert!(wb.sheet(1).unwrap().cell(CellRef::parse("A1").unwrap()).is_none(), "the pointed-at sheet's selection is untouched");
}

const FORMULA: &str = "=SUM(Sheet1!J16:J18)+SUM(Sheet1!L16:L18)";

fn cross_sheet_book() -> Harness {
    let mut session = crate::support::blank_session();
    session.execute("range.setValues", json!({"range": "J16", "values": [[1], [2], [3]]})).unwrap();
    session.execute("range.setValues", json!({"range": "L16", "values": [[4], [5], [6]]})).unwrap();
    session.execute("cell.set", json!({"cell": "B2", "input": "target sentinel"})).unwrap();
    session.execute("home.insertSheet", json!({"name": "Sheet2"})).unwrap();
    session.execute("home.insertSheet", json!({"name": "Sheet3"})).unwrap();
    session.execute("sheet.activate", json!({"sheet": "Sheet2"})).unwrap();
    session.execute("cell.set", json!({"cell": "B2", "input": FORMULA})).unwrap();
    session.execute("selection.set", json!({"range": "B2"})).unwrap();
    crate::support::stepped_harness(session)
}

fn key(h: &mut Harness, key: Key) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(3);
}

fn type_text(h: &mut Harness, text: &str) {
    h.input_mut().events.push(Event::Text(text.into()));
    h.run_steps(3);
}

fn click_tab(h: &mut Harness, name: &str) {
    let pos = h
        .output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == name && s.clip_rect.contains(t.visual_bounding_rect().center()) => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing sheet tab {name}"));
    h.input_mut().events.push(Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(4);
}

fn active_sheet(h: &Harness) -> &str {
    &h.state().session.doc().unwrap().wb.active().unwrap().name
}

fn history(h: &Harness) -> (u64, usize, usize, usize) {
    let s = &h.state().session;
    let d = s.doc().unwrap();
    (d.revision, d.undo.len(), d.redo.len(), s.journal.len())
}

fn assert_outline(h: &Harness, address: &str, index: usize) {
    let app = h.state();
    let sh = app.session.doc().unwrap().wb.active().unwrap();
    let geo = Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll);
    let expected = geo.range_rect(sh, RangeRef::parse(address).unwrap());
    let color = Tokens::get(&h.ctx).ref_color(index, true);
    assert!(
        h.output().shapes.iter().any(|s| match &s.shape {
            Shape::Rect(r) if r.stroke.color == color => r.rect.min.distance(expected.min) <= 1.0 && r.rect.max.distance(expected.max) <= 1.0,
            _ => false,
        }),
        "missing coloured outline for {address}"
    );
}

#[test]
fn reopened_formula_keeps_its_outlines_during_tab_browsing_and_enters_on_the_origin() {
    let mut h = cross_sheet_book();
    let before = history(&h);
    let workbook = h.state().session.doc().unwrap().wb.clone();
    key(&mut h, Key::F2);
    let ed = h.state().editor.as_ref().unwrap();
    assert_eq!(ed.original.as_deref(), Some(FORMULA));
    assert!(!ed.can_point());

    click_tab(&mut h, "Sheet1");
    assert_eq!(active_sheet(&h), "Sheet1");
    assert_eq!(h.state().editor.as_ref().unwrap().text, FORMULA);
    assert_outline(&h, "J16:J18", 0);
    assert_outline(&h, "L16:L18", 1);
    click_tab(&mut h, "Sheet2");
    assert_eq!(active_sheet(&h), "Sheet2");
    assert_eq!(h.state().session.doc().unwrap().selection.a1(), "B2");
    assert_eq!(h.state().editor.as_ref().unwrap().text, FORMULA);
    click_tab(&mut h, "Sheet1");
    assert_eq!(active_sheet(&h), "Sheet1");
    assert_eq!(history(&h), before);
    assert!(std::sync::Arc::ptr_eq(&h.state().session.doc().unwrap().wb, &workbook));

    type_text(&mut h, "+5");
    let edited = format!("{FORMULA}+5");
    assert_eq!(h.state().editor.as_ref().unwrap().text, edited);
    key(&mut h, Key::Enter);
    assert!(h.state().editor.is_none());
    assert_eq!(active_sheet(&h), "Sheet2");
    let d = h.state().session.doc().unwrap();
    let at = CellRef::parse("B2").unwrap();
    let cell = d.wb.active().unwrap().cell(at).unwrap();
    assert_eq!(cell.input_text(), edited);
    assert_eq!(cell.value, Value::Number(26.0));
    assert_eq!(d.wb.sheet(d.wb.sheet_index("Sheet1").unwrap()).unwrap().value(at), Value::text("target sentinel"));
    assert_eq!(d.undo.len(), before.1 + 1);
}

#[test]
fn a_reopened_formula_with_a_localized_error_keeps_its_reference_outline() {
    // CodeRabbit #5388 reported that tab browsing accepted this Polish draft without painting its reference.
    const STORED: &str = "=SUM(Sheet1!J16:J18,#VALUE!)";
    for (language, draft) in [("en", STORED), ("pl", "=SUMA(Sheet1!J16:J18;#ARG!)")] {
        let mut h = cross_sheet_book();
        h.state_mut().session.execute("cell.set", json!({ "cell": "B2", "input": STORED })).unwrap();
        h.state_mut().run("app.language.set", json!({ "language": language })).unwrap();
        h.run_steps(3);
        let before = history(&h);

        key(&mut h, Key::F2);
        let ed = h.state().editor.as_ref().unwrap();
        assert_eq!(ed.text, draft);
        assert!(!ed.can_point());
        click_tab(&mut h, "Sheet1");
        assert_eq!(active_sheet(&h), "Sheet1");
        assert_eq!(h.state().editor.as_ref().unwrap().text, draft);
        assert_outline(&h, "J16:J18", 0);
        assert_eq!(history(&h), before);

        key(&mut h, Key::Escape);
        assert!(h.state().editor.is_none());
        assert_eq!(active_sheet(&h), "Sheet1");
        assert_eq!(history(&h), before);
        let wb = &h.state().session.doc().unwrap().wb;
        let origin = wb.sheet(wb.sheet_index("Sheet2").unwrap()).unwrap();
        assert_eq!(origin.cell(CellRef::parse("B2").unwrap()).unwrap().input_text(), STORED);
    }
}

#[test]
fn f4_cycles_reference_anchors_without_changing_sheet_qualifiers() {
    // CodeRabbit #5388 reported that F4 could turn the first sheet name into a cell address.
    let cases = [
        ("en", "=SUM(Sheet1:Sheet3!A1)", "=SUM(Sheet1:Sheet3!A1)", "=SUM(Sheet1:Sheet3!$A$1)", ")", true),
        ("pl", "=SUM(Sheet1:Sheet3!A1,#VALUE!)", "=SUMA(Sheet1:Sheet3!A1;#ARG!)", "=SUMA(Sheet1:Sheet3!$A$1;#ARG!)", ";#ARG!)", true),
        (
            "en",
            "=SUM('Łącze! O''Brien, East:Week 2'!$A1:B$2)",
            "=SUM('Łącze! O''Brien, East:Week 2'!$A1:B$2)",
            "=SUM('Łącze! O''Brien, East:Week 2'!A1:$B2)",
            ")",
            false,
        ),
        ("en", "=SUM(A1:B2,C3)", "=SUM(A1:B2,C3)", "=SUM($A$1:$B$2,C3)", ",C3)", false),
        ("en", "=SUM($C:D)", "=SUM($C:D)", "=SUM(C:$D)", ")", false),
    ];
    for (language, stored, draft, cycled, tail, browse) in cases {
        let mut session = crate::support::blank_session();
        for name in ["Sheet2", "Sheet3", "Łącze! O'Brien, East", "Week 2", "Origin"] {
            session.execute("home.insertSheet", json!({ "name": name })).unwrap();
        }
        session.execute("sheet.activate", json!({ "sheet": "Origin" })).unwrap();
        session.execute("cell.set", json!({ "cell": "F8", "input": stored })).unwrap();
        session.execute("selection.set", json!({ "range": "F8" })).unwrap();
        let mut h = crate::support::stepped_harness(session);
        h.state_mut().run("app.language.set", json!({ "language": language })).unwrap();
        let before = history(&h);

        key(&mut h, Key::F2);
        assert_eq!(h.state().editor.as_ref().unwrap().text, draft);
        if browse {
            click_tab(&mut h, "Sheet1");
            assert_eq!(active_sheet(&h), "Sheet1");
        }
        for _ in tail.chars() {
            key(&mut h, Key::ArrowLeft);
        }
        let ed = h.state().editor.as_ref().unwrap();
        assert_eq!(ed.caret, draft.strip_suffix(tail).unwrap().chars().count());

        key(&mut h, Key::F4);
        let ed = h.state().editor.as_ref().unwrap();
        assert_eq!(ed.text, cycled);
        assert_eq!(ed.caret, cycled.strip_suffix(tail).unwrap().chars().count());
        key(&mut h, Key::Escape);
        assert!(h.state().editor.is_none());
        assert_eq!(active_sheet(&h), if browse { "Sheet1" } else { "Origin" });
        assert_eq!(history(&h), before);
        let wb = &h.state().session.doc().unwrap().wb;
        let origin = wb.sheet(wb.sheet_index("Origin").unwrap()).unwrap();
        assert_eq!(origin.cell(CellRef::parse("F8").unwrap()).unwrap().input_text(), stored);
    }
}

#[test]
fn f4_normalizes_a_numeric_row_endpoint_before_anchoring_it() {
    for row in ["5", "5,0"] {
        let mut h = cross_sheet_book();
        h.state_mut().run("app.language.set", json!({"language": "pl"})).unwrap();
        let before = history(&h);
        h.state_mut().begin_edit(Some("=".into()), true);
        h.run_steps(3);
        type_text(&mut h, &format!("SUMA(3:{row};#ARG!)"));
        for _ in ";#ARG!)".chars() {
            key(&mut h, Key::ArrowLeft);
        }
        let ed = h.state().editor.as_ref().unwrap();
        assert_eq!(ed.text, format!("=SUMA(3:{row};#ARG!)"));
        assert_eq!(ed.caret, "=SUMA(3:".len() + row.len());

        key(&mut h, Key::F4);
        let ed = h.state().editor.as_ref().unwrap();
        assert_eq!(ed.text, "=SUMA($3:$5;#ARG!)");
        assert_eq!(ed.caret, "=SUMA($3:$5".len());
        key(&mut h, Key::Enter);
        assert!(h.state().editor.is_none());
        let at = CellRef::parse("B2").unwrap();
        let doc = h.state().session.doc().unwrap();
        assert_eq!(doc.wb.active().unwrap().cell(at).unwrap().input_text(), "=SUM($3:$5,#VALUE!)");
        assert_eq!(doc.undo.len(), before.1 + 1);

        h.state_mut().run("edit.undo", json!({})).unwrap();
        let doc = h.state().session.doc().unwrap();
        assert_eq!(doc.wb.active().unwrap().cell(at).unwrap().input_text(), FORMULA);
    }
}

#[test]
fn unchanged_enter_from_a_referenced_tab_moves_on_the_origin_without_an_edit() {
    let mut h = cross_sheet_book();
    let before = history(&h);
    let workbook = h.state().session.doc().unwrap().wb.clone();
    key(&mut h, Key::F2);
    click_tab(&mut h, "Sheet1");
    assert_eq!(active_sheet(&h), "Sheet1");
    assert_eq!(h.state().editor.as_ref().unwrap().text, FORMULA);
    let target_selection = h.state().session.doc().unwrap().selection.clone();

    key(&mut h, Key::Enter);
    assert!(h.state().editor.is_none());
    assert_eq!(active_sheet(&h), "Sheet2");
    assert_eq!(history(&h), (before.0, before.1, before.2, before.3 + 1));
    let session = &h.state().session;
    let doc = session.doc().unwrap();
    assert_eq!(session.journal[before.3].0, "selection.move");
    assert!(std::sync::Arc::ptr_eq(&doc.wb, &workbook));
    assert_eq!(doc.selection.a1(), "B3");
    assert_eq!(doc.wb.active().unwrap().cell(CellRef::parse("B2").unwrap()).unwrap().input_text(), FORMULA);

    click_tab(&mut h, "Sheet1");
    assert_eq!(h.state().session.doc().unwrap().selection, target_selection);
}

#[test]
fn a_reversed_sheet_span_can_be_browsed_and_outlined_in_workbook_order() {
    let mut session = crate::support::blank_session();
    for name in ["Zulu", "Aardvark", "Middle", "Origin"] {
        session.execute("home.insertSheet", json!({"name": name})).unwrap();
    }
    let text = "=SUM(Middle:Zulu!J16:J18)";
    session.execute("cell.set", json!({"cell": "B2", "input": text})).unwrap();
    session.execute("selection.set", json!({"range": "B2"})).unwrap();
    let mut h = crate::support::stepped_harness(session);
    let before = history(&h);
    key(&mut h, Key::F2);
    for name in ["Zulu", "Aardvark", "Middle"] {
        click_tab(&mut h, name);
        assert_eq!(active_sheet(&h), name);
        assert_eq!(h.state().editor.as_ref().unwrap().text, text);
        assert_outline(&h, "J16:J18", 0);
    }
    assert_eq!(history(&h), before);

    click_tab(&mut h, "Sheet1");
    assert_eq!(active_sheet(&h), "Sheet1");
    assert!(h.state().editor.is_none());
    let doc = h.state().session.doc().unwrap();
    let origin = doc.wb.sheet(doc.wb.sheet_index("Origin").unwrap()).unwrap();
    assert_eq!(origin.cell(CellRef::parse("B2").unwrap()).unwrap().input_text(), text);
    assert_eq!(doc.undo.len(), before.1);
}

#[test]
fn escape_on_a_referenced_sheet_discards_the_same_draft() {
    let mut h = cross_sheet_book();
    let before = history(&h);
    key(&mut h, Key::F2);
    click_tab(&mut h, "Sheet1");
    type_text(&mut h, "+5");
    assert_eq!(h.state().editor.as_ref().unwrap().text, format!("{FORMULA}+5"));
    key(&mut h, Key::Escape);
    assert!(h.state().editor.is_none());
    assert_eq!(active_sheet(&h), "Sheet1");
    assert_eq!(history(&h), before);
    let wb = &h.state().session.doc().unwrap().wb;
    let origin = wb.sheet(wb.sheet_index("Sheet2").unwrap()).unwrap();
    assert_eq!(origin.cell(CellRef::parse("B2").unwrap()).unwrap().input_text(), FORMULA);
}

#[test]
fn other_tab_clicks_keep_their_existing_edit_rules() {
    let mut unrelated = cross_sheet_book();
    key(&mut unrelated, Key::F2);
    assert!(unrelated.state().editor.is_some());
    click_tab(&mut unrelated, "Sheet3");
    assert_eq!(active_sheet(&unrelated), "Sheet3");
    assert!(unrelated.state().editor.is_none());

    let mut invalid = cross_sheet_book();
    key(&mut invalid, Key::F2);
    type_text(&mut invalid, ")");
    let before = history(&invalid);
    click_tab(&mut invalid, "Sheet1");
    assert_eq!(active_sheet(&invalid), "Sheet2");
    assert_eq!(invalid.state().editor.as_ref().unwrap().text, format!("{FORMULA})"));
    assert!(invalid.state().message.is_some());
    assert_eq!(history(&invalid), before);

    let mut plain = cross_sheet_book();
    plain.state_mut().begin_edit(Some("replacement".into()), false);
    plain.run_steps(3);
    click_tab(&mut plain, "Sheet1");
    assert!(plain.state().editor.is_none());
    assert_eq!(active_sheet(&plain), "Sheet1");
    let wb = &plain.state().session.doc().unwrap().wb;
    let origin = wb.sheet(wb.sheet_index("Sheet2").unwrap()).unwrap();
    assert_eq!(origin.value(CellRef::parse("B2").unwrap()), Value::text("replacement"));

    let mut point = cross_sheet_book();
    point.state_mut().begin_edit(Some("=SUM(".into()), false);
    point.run_steps(3);
    click_tab(&mut point, "Sheet1");
    assert_eq!(active_sheet(&point), "Sheet1");
    let ed = point.state().editor.as_ref().unwrap();
    assert_eq!(ed.text, "=SUM(");
    assert!(ed.can_point());

    let mut hidden = cross_sheet_book();
    hidden.state_mut().session.prefs.formula_bar = false;
    hidden.run_steps(3);
    key(&mut hidden, Key::F2);
    assert!(hidden.state().editor.is_some());
    click_tab(&mut hidden, "Sheet1");
    assert_eq!(active_sheet(&hidden), "Sheet1");
    assert!(hidden.state().editor.is_none());
}
