//! Cell indent width follows three spaces of the workbook's Normal style font.

use egui::Shape;
use gridcraft_engine::Session;
use gridcraft_engine::model::{StyleId, StyleTable};
use gridcraft_ui_egui::{SheetApp, grid::Geo};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn build_harness(normal_font: Option<(&str, f32)>) -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    if let Some((name, size)) = normal_font {
        let d = s.doc_mut().unwrap();
        let mut wb = (*d.wb).clone();
        let mut normal = wb.styles.get(StyleId::DEFAULT).clone();
        normal.font.name = name.into();
        normal.font.size = size;
        wb.styles = StyleTable::with_default(normal);
        d.wb = std::sync::Arc::new(wb);
    }
    s.execute("home.columnWidth", json!({"cols": "A:A", "width": 160})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "LeftPlain"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "LeftIndented"})).unwrap();
    s.execute("home.formatCells", json!({"range": "A2", "style": {"align": {"h": "Left", "indent": 1}}})).unwrap();
    s.execute("cell.set", json!({"cell": "A3", "input": "RightPlain"})).unwrap();
    s.execute("home.formatCells", json!({"range": "A3", "style": {"align": {"h": "Right"}}})).unwrap();
    s.execute("cell.set", json!({"cell": "A4", "input": "RightIndented"})).unwrap();
    s.execute("home.formatCells", json!({"range": "A4", "style": {"align": {"h": "Right", "indent": 1}}})).unwrap();
    s.execute("selection.set", json!({"range": "H20"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    h
}

/// Painted `(left_x, right_x)` of the text shape matching `text`.
fn text_span(h: &Harness, text: &str) -> (f32, f32) {
    h.output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == text => Some((t.pos.x, t.pos.x + t.galley.size().x)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("text {text:?} was not painted"))
}

fn assert_indent_step(normal_font: Option<(&str, f32)>, expected_sheet_px: f32) {
    let h = build_harness(normal_font);
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let expected = expected_sheet_px * geo.z;

    let (lp_x, _) = text_span(&h, "LeftPlain");
    let (li_x, _) = text_span(&h, "LeftIndented");
    assert!((li_x - lp_x - expected).abs() < 0.05, "left indent: got {}, expected {expected}", li_x - lp_x);

    let (_, rp_end) = text_span(&h, "RightPlain");
    let (_, ri_end) = text_span(&h, "RightIndented");
    assert!((rp_end - ri_end - expected).abs() < 0.05, "right indent: got {}, expected {expected}", rp_end - ri_end);
}

#[test]
fn cell_indent_follows_normal_font_step() {
    assert_indent_step(None, 9.0);
    assert_indent_step(Some(("Arial", 10.0)), 12.0);
}

#[test]
fn indented_text_overflows_into_empty_neighbour() {
    let mut s = Session::new();
    s.new_workbook();
    {
        let d = s.doc_mut().unwrap();
        let mut wb = (*d.wb).clone();
        let mut normal = wb.styles.get(StyleId::DEFAULT).clone();
        normal.font.name = "Arial".into();
        normal.font.size = 10.0;
        wb.styles = StyleTable::with_default(normal);
        d.wb = std::sync::Arc::new(wb);
    }
    // Column A is wide enough for "SampleText" unindented, but indent=2 (24 px) pushes its right
    // edge past column A so the clip rect must expand into empty column B.
    s.execute("home.columnWidth", json!({"cols": "A:A", "width": 72})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "SampleText"})).unwrap();
    s.execute("home.formatCells", json!({"range": "A1", "style": {"align": {"h": "Left", "indent": 2}}})).unwrap();
    s.execute("selection.set", json!({"range": "H20"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let a1_right = geo.cell_rect(sheet, gridcraft_engine::core::CellRef::parse("A1").unwrap()).right();
    let (clip_right, text_right) = h
        .output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == "SampleText" => Some((s.clip_rect.right(), t.pos.x + t.galley.size().x)),
            _ => None,
        })
        .expect("A1 text was painted");
    assert!(text_right > a1_right, "indented text extends past column A ({text_right} vs {a1_right})");
    assert!(clip_right >= text_right, "clip rect expanded into neighbour B ({clip_right} vs {text_right})");
}

#[test]
fn right_aligned_indented_text_overflows_left_into_empty_neighbour() {
    let mut s = Session::new();
    s.new_workbook();
    {
        let d = s.doc_mut().unwrap();
        let mut wb = (*d.wb).clone();
        let mut normal = wb.styles.get(StyleId::DEFAULT).clone();
        normal.font.name = "Arial".into();
        normal.font.size = 10.0;
        wb.styles = StyleTable::with_default(normal);
        d.wb = std::sync::Arc::new(wb);
    }
    // Column B fits "SampleText" unindented, but Right alignment + indent=2 (24 px) pushes its
    // left edge past column B so the clip rect must expand left into empty column A.
    s.execute("home.columnWidth", json!({"cols": "B:B", "width": 72})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "SampleText"})).unwrap();
    s.execute("home.formatCells", json!({"range": "B1", "style": {"align": {"h": "Right", "indent": 2}}})).unwrap();
    s.execute("selection.set", json!({"range": "H20"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let b1_left = geo.cell_rect(sheet, gridcraft_engine::core::CellRef::parse("B1").unwrap()).left();
    let (clip_left, text_left) = h
        .output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == "SampleText" => Some((s.clip_rect.left(), t.pos.x)),
            _ => None,
        })
        .expect("B1 text was painted");
    assert!(text_left < b1_left, "right-aligned indented text extends left past column B ({text_left} vs {b1_left})");
    assert!(clip_left <= text_left, "clip rect expanded left into neighbour A ({clip_left} vs {text_left})");
}

#[test]
fn indented_fill_format_stays_within_cell() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.columnWidth", json!({"cols": "A:A", "width": 120})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "Revenue"})).unwrap();
    s.execute("home.formatCells", json!({"range": "A1", "style": {"num_fmt": "@*.", "align": {"h": "Left", "indent": 2}}})).unwrap();
    s.execute("selection.set", json!({"range": "H20"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let a1_right = geo.cell_rect(sheet, gridcraft_engine::core::CellRef::parse("A1").unwrap()).right();
    let (clip_right, text_right) = h
        .output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text.starts_with("Revenue.") => Some((s.clip_rect.right(), t.pos.x + t.galley.size().x)),
            _ => None,
        })
        .expect("A1 dot-leader text was painted");
    assert!(text_right <= a1_right + 0.5, "indented fill format must stay inside A1 ({text_right} vs {a1_right})");
    assert!(clip_right <= a1_right + 0.5, "indented fill format must not expand clip into B1 ({clip_right} vs {a1_right})");
}

#[test]
fn centered_indented_text_does_not_wrap_or_shrink_for_unused_indent() {
    let mut s = Session::new();
    s.new_workbook();
    {
        let d = s.doc_mut().unwrap();
        let mut wb = (*d.wb).clone();
        let mut normal = wb.styles.get(StyleId::DEFAULT).clone();
        normal.font.name = "Courier New".into();
        normal.font.size = 10.0;
        wb.styles = StyleTable::with_default(normal);
        d.wb = std::sync::Arc::new(wb);
    }
    // Courier New 10 gives 24 px/indent (48 px at indent=2). An 80 px column fits "WrapTest" and
    // "ShrinkMe" centered, but reserving unused indent would leave only 27 px and force wrap/shrink.
    s.execute("home.columnWidth", json!({"cols": "A:A", "width": 80})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "WrapTest"})).unwrap();
    s.execute(
        "home.formatCells",
        json!({"range": "A1", "style": {"font": {"name": "Calibri", "size": 11.0}, "align": {"h": "Center", "indent": 2, "wrap": true}}}),
    )
    .unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "ShrinkMe"})).unwrap();
    s.execute(
        "home.formatCells",
        json!({"range": "A2", "style": {"font": {"name": "Calibri", "size": 11.0}, "align": {"h": "Center", "indent": 2, "shrink": true}}}),
    )
    .unwrap();
    s.execute("cell.set", json!({"cell": "A3", "input": "RefPlain"})).unwrap();
    s.execute(
        "home.formatCells",
        json!({"range": "A3", "style": {"font": {"name": "Calibri", "size": 11.0}, "align": {"h": "Center", "shrink": true}}}),
    )
    .unwrap();
    s.execute("selection.set", json!({"range": "H20"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);

    let rows_of = |text: &str| {
        h.output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.job.text == text => Some(t.galley.rows.len()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{text:?} was not painted"))
    };
    let font_size_of = |text: &str| {
        h.output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.job.text == text => Some(t.galley.job.sections[0].format.font_id.size),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{text:?} was not painted"))
    };
    assert_eq!(rows_of("WrapTest"), 1, "centered indented wrapped text must not wrap for unused indent");
    assert!(
        (font_size_of("ShrinkMe") - font_size_of("RefPlain")).abs() < 0.05,
        "centered indented shrink-to-fit text must keep full font size ({} vs {})",
        font_size_of("ShrinkMe"),
        font_size_of("RefPlain")
    );
}

#[test]
fn indented_fill_format_with_zero_repeats_stays_clipped_to_cell() {
    let mut s = Session::new();
    s.new_workbook();
    {
        let d = s.doc_mut().unwrap();
        let mut wb = (*d.wb).clone();
        let mut normal = wb.styles.get(StyleId::DEFAULT).clone();
        normal.font.name = "Courier New".into();
        normal.font.size = 10.0;
        wb.styles = StyleTable::with_default(normal);
        d.wb = std::sync::Arc::new(wb);
    }
    // Courier New 10 gives 48 px at indent=2, so "Revenue" + indent exceeds the 64 px column and
    // produces 0 fill repeats; repeat-fill text must still stay clipped to column A.
    s.execute("home.columnWidth", json!({"cols": "A:A", "width": 64})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "Revenue"})).unwrap();
    s.execute(
        "home.formatCells",
        json!({"range": "A1", "style": {"font": {"name": "Calibri", "size": 11.0}, "num_fmt": "@*.", "align": {"h": "Left", "indent": 2}}}),
    )
    .unwrap();
    s.execute("selection.set", json!({"range": "H20"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let a1_right = geo.cell_rect(sheet, gridcraft_engine::core::CellRef::parse("A1").unwrap()).right();
    let clip_right = h
        .output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == "Revenue" => Some(s.clip_rect.right()),
            _ => None,
        })
        .expect("A1 zero-repeat fill text was painted");
    assert!(clip_right <= a1_right + 0.5, "zero-repeat indented fill format must not expand clip into B1 ({clip_right} vs {a1_right})");
}

#[test]
fn right_aligned_indented_number_hashes_when_indent_leaves_no_room() {
    let mut s = Session::new();
    s.new_workbook();
    {
        let d = s.doc_mut().unwrap();
        let mut wb = (*d.wb).clone();
        let mut normal = wb.styles.get(StyleId::DEFAULT).clone();
        normal.font.name = "Courier New".into();
        normal.font.size = 10.0;
        wb.styles = StyleTable::with_default(normal);
        d.wb = std::sync::Arc::new(wb);
    }
    // Courier New 10 gives 48 px at indent=2, leaving ~11 px inside a 64 px column for A1's
    // right-aligned number (so it must hash instead of clipping leading digits), whereas centered
    // A2 ignores unused indent and still displays "1234".
    s.execute("home.columnWidth", json!({"cols": "A:A", "width": 64})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "1234"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "1234"})).unwrap();
    s.execute(
        "home.formatCells",
        json!({"range": "A1", "style": {"font": {"name": "Calibri", "size": 11.0}, "num_fmt": "0", "align": {"h": "Right", "indent": 2}}}),
    )
    .unwrap();
    s.execute(
        "home.formatCells",
        json!({"range": "A2", "style": {"font": {"name": "Calibri", "size": 11.0}, "num_fmt": "0", "align": {"h": "Center", "indent": 2}}}),
    )
    .unwrap();
    s.execute("selection.set", json!({"range": "H20"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let a1_rect = geo.cell_rect(sheet, gridcraft_engine::core::CellRef::parse("A1").unwrap());
    let a2_rect = geo.cell_rect(sheet, gridcraft_engine::core::CellRef::parse("A2").unwrap());
    let text_in = |rect: egui::Rect| {
        h.output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t)
                    if s.clip_rect.left() >= rect.left() - 1.0
                        && s.clip_rect.right() <= rect.right() + 1.0
                        && t.pos.y >= rect.top() - 2.0
                        && t.pos.y <= rect.bottom() + 2.0
                        && t.pos.x <= rect.right() =>
                {
                    Some(t.galley.job.text.clone())
                }
                _ => None,
            })
            .expect("cell text was painted")
    };
    let a1_text = text_in(a1_rect);
    let a2_text = text_in(a2_rect);
    assert!(a1_text.starts_with('#') && a1_text.chars().all(|c| c == '#'), "right-aligned indented number must hash, got {a1_text:?}");
    assert_eq!(a2_text, "1234", "centered indented number must not hash for unused indent");
}

#[test]
fn right_aligned_indented_general_number_shrinks_instead_of_hashing() {
    let mut s = Session::new();
    s.new_workbook();
    // Calibri 11 gives 9 px/indent (36 px at indent=4). In a 64 px column, "1234" under General
    // with shrink-to-fit enabled must shrink its digits to fit rather than turning into hashes.
    s.execute("home.columnWidth", json!({"cols": "A:A", "width": 64})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "1234"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "1234"})).unwrap();
    s.execute("cell.set", json!({"cell": "A3", "input": "1234"})).unwrap();
    s.execute(
        "home.formatCells",
        json!({"range": "A1", "style": {"font": {"name": "Calibri", "size": 11.0}, "align": {"h": "Right", "indent": 4, "shrink": true}}}),
    )
    .unwrap();
    s.execute("home.formatCells", json!({"range": "A2", "style": {"font": {"name": "Calibri", "size": 11.0}, "align": {"h": "Right", "indent": 4}}}))
        .unwrap();
    s.execute("home.formatCells", json!({"range": "A3", "style": {"font": {"name": "Calibri", "size": 11.0}, "align": {"h": "Right"}}})).unwrap();
    s.execute("selection.set", json!({"range": "H20"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let a1_rect = geo.cell_rect(sheet, gridcraft_engine::core::CellRef::parse("A1").unwrap());
    let a2_rect = geo.cell_rect(sheet, gridcraft_engine::core::CellRef::parse("A2").unwrap());
    let a3_rect = geo.cell_rect(sheet, gridcraft_engine::core::CellRef::parse("A3").unwrap());
    let text_in = |rect: egui::Rect| {
        h.output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t)
                    if s.clip_rect.left() >= rect.left() - 1.0
                        && s.clip_rect.right() <= rect.right() + 1.0
                        && t.pos.y >= rect.top() - 2.0
                        && t.pos.y <= rect.bottom() + 2.0
                        && t.pos.x <= rect.right() =>
                {
                    Some((t.galley.job.text.clone(), t.galley.job.sections[0].format.font_id.size))
                }
                _ => None,
            })
            .expect("cell text was painted")
    };
    let (a1_text, a1_size) = text_in(a1_rect);
    let (a2_text, _) = text_in(a2_rect);
    let (a3_text, a3_size) = text_in(a3_rect);
    assert_eq!(a3_text, "1234", "unindented reference number must display its digits");
    assert_eq!(a1_text, "1234", "shrink-to-fit General number must preserve digits instead of hashing");
    assert!(a1_size < a3_size, "shrink-to-fit indented General number should shrink font size ({a1_size} vs {a3_size})");
    assert!(a2_text.starts_with('#') && a2_text.chars().all(|c| c == '#'), "non-shrinking indented General number must hash, got {a2_text:?}");
}
