//! Overflowing text stays visible in its empty neighbours when its own cell is scrolled out (#1613).

use egui::{Rect, Shape};
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::{SheetApp, grid::Geo};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

const LEFT: &str = "This is a very long left-aligned text that overflows into many empty neighbouring cells";
const RIGHT: &str = "This is a very long right-aligned text that overflows into many empty neighbouring cells";

fn harness(setup: impl FnOnce(&mut Session)) -> Harness {
    harness_with_size(egui::vec2(1200.0, 800.0), setup)
}

fn harness_with_size(size: egui::Vec2, setup: impl FnOnce(&mut Session)) -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    setup(&mut s);
    s.execute("selection.set", json!({"range": "A20"})).unwrap();
    let mut h = crate::common::builder().with_size(size).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    h
}

/// Scroll so that `col` is the first column of the scrolled area.
fn scroll_to_col(h: &mut Harness, col: u32) {
    let app = h.state_mut();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let fc = sheet.freeze.map(|f| f.1).unwrap_or(0);
    let x = (sheet.col_left(col) - sheet.col_left(fc)) as f32;
    app.view_mut().unwrap().scroll.x = x;
    h.run_steps(4);
}

/// Clip rects of the painted text shapes whose text is `text`.
fn text_clips(h: &Harness, text: &str) -> Vec<Rect> {
    h.output()
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == text => Some(s.clip_rect),
            _ => None,
        })
        .collect()
}

/// Painted extents of the text shapes whose text is `text`, cut to their clip rects.
fn text_visible_rects(h: &Harness, text: &str) -> Vec<Rect> {
    h.output()
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == text => Some(t.visual_bounding_rect().intersect(s.clip_rect)),
            _ => None,
        })
        .collect()
}

fn cell_rect(h: &Harness, cell: &str) -> Rect {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    geo.cell_rect(sheet, CellRef::parse(cell).unwrap())
}

#[test]
fn wrap_text_keeps_dates_on_one_line_in_the_grid() {
    let h = harness(|s| {
        s.execute("range.setValues", json!({"range": "A1:B1", "values": [[46363, 46363]]})).unwrap();
        s.execute("home.numberFormat", json!({"range": "A1:B1", "code": "mm/dd/yyyy"})).unwrap();
        s.execute("home.wrapText", json!({"range": "A1:B1", "on": true})).unwrap();
        s.execute("home.columnWidth", json!({"cols": "A:A", "width": 30})).unwrap();
        s.execute("home.columnWidth", json!({"cols": "B:B", "width": 120})).unwrap();
    });
    let a1 = cell_rect(&h, "A1");
    let b1 = cell_rect(&h, "B1");
    let mut hashes = false;
    let mut date = false;
    for shape in &h.output().shapes {
        if let Shape::Text(text) = &shape.shape {
            let bounds = text.visual_bounding_rect().intersect(shape.clip_rect);
            let shown = text.galley.text();
            if bounds.intersect(a1).is_positive() && !shown.is_empty() && shown.chars().all(|c| c == '#') {
                hashes = text.galley.rows.len() == 1;
            }
            if bounds.intersect(b1).is_positive() && shown == "12/07/2026" {
                date = text.galley.rows.len() == 1;
            }
        }
    }
    assert!(hashes, "the narrow date is replaced by a line of hashes");
    assert!(date, "the wide date is drawn in full on one line");
}

#[test]
fn wrap_takes_precedence_over_shrink_to_fit_for_dates_in_the_grid() {
    let h = harness(|s| {
        s.execute("range.setValues", json!({"range": "A1:B1", "values": [[46363, 46363]]})).unwrap();
        s.execute("home.numberFormat", json!({"range": "A1:B1", "code": "mm/dd/yyyy"})).unwrap();
        s.execute("home.formatCells", json!({"range": "A1", "style": {"align": {"wrap": true, "shrink": true}}})).unwrap();
        s.execute("home.formatCells", json!({"range": "B1", "style": {"align": {"shrink": true}}})).unwrap();
        s.execute("home.columnWidth", json!({"cols": "A:B", "width": 30})).unwrap();
    });
    let a1 = cell_rect(&h, "A1");
    let b1 = cell_rect(&h, "B1");
    let hashes = h.output().shapes.iter().any(|shape| {
        let Shape::Text(text) = &shape.shape else { return false };
        let shown = text.galley.text();
        !shown.is_empty() && shown.chars().all(|ch| ch == '#') && text.visual_bounding_rect().intersect(shape.clip_rect).intersect(a1).is_positive()
    });
    assert!(hashes, "the cell with Wrap Text and Shrink to Fit shows hashes");
    let full_date = h.output().shapes.iter().any(|shape| {
        let Shape::Text(text) = &shape.shape else { return false };
        let bounds = text.visual_bounding_rect();
        text.galley.text() == "12/07/2026" && b1.contains_rect(bounds) && shape.clip_rect.expand(1.0).contains_rect(bounds)
    });
    assert!(full_date, "the equally narrow cell with Shrink to Fit alone shows the full date");
}

#[test]
fn rotated_wrapped_dates_fit_the_row_height_in_the_grid() {
    for (angle, radians) in [("up", -std::f32::consts::FRAC_PI_2), ("down", std::f32::consts::FRAC_PI_2)] {
        let h = harness(|s| {
            s.execute("range.setValues", json!({"range": "A1:B2", "values": [[46363, null], [null, 46363]]})).unwrap();
            s.execute("home.numberFormat", json!({"range": "A1:B2", "code": "mm/dd/yyyy"})).unwrap();
            s.execute("home.wrapText", json!({"range": "A1:B2", "on": true})).unwrap();
            s.execute("home.orientation", json!({"range": "A1:B2", "angle": angle})).unwrap();
            s.execute("home.columnWidth", json!({"cols": "A:A", "width": 30})).unwrap();
            s.execute("home.columnWidth", json!({"cols": "B:B", "width": 120})).unwrap();
            s.execute("home.rowHeight", json!({"rows": "1:1", "height": 160})).unwrap();
            s.execute("home.rowHeight", json!({"rows": "2:2", "height": 30})).unwrap();
        });
        let a1 = cell_rect(&h, "A1");
        let b2 = cell_rect(&h, "B2");
        let mut tall_date = false;
        let mut short_hashes = false;
        for shape in &h.output().shapes {
            let Shape::Text(text) = &shape.shape else { continue };
            if (text.angle - radians).abs() >= 0.001 || text.galley.rows.len() != 1 {
                continue;
            }
            let bounds = text.visual_bounding_rect();
            let shown = text.galley.text();
            if shown == "12/07/2026" && bounds.intersects(a1) {
                assert!(shape.clip_rect.expand(1.0).contains_rect(bounds), "{angle}: the tall cell shows the whole date");
                tall_date = true;
            }
            if !shown.is_empty() && shown.chars().all(|ch| ch == '#') && bounds.intersect(shape.clip_rect).intersect(b2).is_positive() {
                short_hashes = true;
            }
        }
        assert!(tall_date, "{angle}: the narrow column still draws the full date vertically");
        assert!(short_hashes, "{angle}: a wide column still shows hashes when the row is too short");
    }
}

#[test]
fn overflow_text_stays_visible_when_source_cell_scrolls_out_left() {
    let mut h = harness(|s| {
        s.execute("cell.set", json!({"cell": "B1", "input": LEFT})).unwrap();
    });
    assert!(!text_clips(&h, LEFT).is_empty(), "B1 is drawn before scrolling");
    scroll_to_col(&mut h, 2);
    let c1 = cell_rect(&h, "C1");
    let clips = text_clips(&h, LEFT);
    assert!(clips.iter().any(|r| r.intersects(c1.shrink(1.0))), "B1's overflow is still drawn into C1 after scrolling: {clips:?}");
}

#[test]
fn right_aligned_overflow_stays_visible_when_source_cell_is_right_of_view() {
    let mut h = harness(|s| {
        s.execute("cell.set", json!({"cell": "Z1", "input": RIGHT})).unwrap();
        s.execute("home.formatCells", json!({"range": "Z1", "style": {"align": {"h": "Right"}}})).unwrap();
    });
    // Scroll so that Z1 starts just past the right edge of the cell area.
    {
        let app = h.state_mut();
        let sheet = app.session.active().unwrap().wb.active().unwrap();
        let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
        let x = sheet.col_left(25) as f32 - (geo.cells.width() - geo.frozen_w) / geo.z - 2.0;
        app.view_mut().unwrap().scroll.x = x;
    }
    h.run_steps(4);
    let (y1, z1, cells) = {
        let app = h.state();
        let sheet = app.session.active().unwrap().wb.active().unwrap();
        let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
        (geo.cell_rect(sheet, CellRef::parse("Y1").unwrap()), geo.cell_rect(sheet, CellRef::parse("Z1").unwrap()), geo.cells)
    };
    assert!(z1.left() >= cells.right(), "Z1 is out of view on the right ({z1:?} vs {cells:?})");
    let visible = y1.intersect(cells).shrink(1.0);
    let clips = text_clips(&h, RIGHT);
    assert!(clips.iter().any(|r| r.intersects(visible)), "Z1's overflow is drawn into Y1: {clips:?} vs {visible:?}");
}

#[test]
fn scrolled_overflow_does_not_draw_over_frozen_columns() {
    let mut h = harness(|s| {
        s.execute("cell.set", json!({"cell": "C1", "input": LEFT})).unwrap();
        s.execute("view.freezePanes", json!({"cell": "B2"})).unwrap();
    });
    scroll_to_col(&mut h, 4);
    let a1 = cell_rect(&h, "A1");
    let e1 = cell_rect(&h, "E1");
    let clips = text_clips(&h, LEFT);
    assert!(clips.iter().any(|r| r.intersects(e1.shrink(1.0))), "C1's overflow reaches E1: {clips:?}");
    assert!(clips.iter().all(|r| !r.intersects(a1.shrink(1.0))), "C1's overflow stays out of frozen column A: {clips:?}");
}

/// Fully fitting wrapped lines retain the whole cell clip, including
/// room for glyphs extending below their logical line boxes.
#[test]
fn wrapped_text_fitting_lines_keep_full_cell_clip() {
    const TEXT: &str = "Short wrapped text with two or three lines.";

    let h = harness(|s| {
        s.execute("home.columnWidth", json!({"cols": "B:B", "chars": 15})).unwrap();
        s.execute("cell.set", json!({"cell": "B3", "input": TEXT})).unwrap();
        s.execute("home.wrapText", json!({"range": "B3", "on": true})).unwrap();
        s.execute("home.formatCells", json!({"range": "B3", "style": {"align": {"v": "Top"}}})).unwrap();
        s.execute("home.rowHeight", json!({"rows": "3:3", "height": 120})).unwrap();
    });

    let cell = cell_rect(&h, "B3");

    let shapes: Vec<_> = h
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Text(t) if t.galley.job.text == TEXT => Some((t, shape.clip_rect)),
            _ => None,
        })
        .collect();

    assert_eq!(shapes.len(), 1, "expected one wrapped text shape");

    let (text, clip) = shapes[0];

    assert!(text.galley.rows.len() >= 2, "text must wrap");
    assert!(text.galley.size().y < cell.height(), "all lines must fit");

    let last_bottom = text.pos.y + text.galley.rows.last().unwrap().rect().bottom();

    assert!(last_bottom < cell.bottom() - 1.0, "room must remain below the final line");

    assert!((clip.bottom() - cell.bottom()).abs() <= 0.5, "full cell clip must be retained: clip={clip:?}, cell={cell:?}");
}
/// Issue #2752: fixed-height wrapped cells must not paint
/// a fraction of a text line against the next row's border.
#[test]
fn wrapped_text_in_fixed_height_row_shows_only_complete_lines() {
    const TEXT: &str = "Row 3 target. This is intentionally long text that must wrap \
         across many lines within a narrow column. It must never \
         paint over the next row.";

    let h = harness(|s| {
        s.execute("home.columnWidth", json!({"cols": "B:B", "chars": 12})).unwrap();

        s.execute("cell.set", json!({"cell": "B3", "input": TEXT})).unwrap();

        s.execute("home.wrapText", json!({"range": "B3", "on": true})).unwrap();

        s.execute("home.formatCells", json!({"range": "B3", "style": {"align": {"v": "Top"}}})).unwrap();

        // Apply the custom height after Wrap Text so AutoFit
        // cannot expand the row for this scenario.
        s.execute("home.rowHeight", json!({"rows": "3:3", "height": 62.67})).unwrap();
    });

    let cell = cell_rect(&h, "B3");

    let shapes: Vec<_> = h
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Text(t) if t.galley.job.text == TEXT => Some((t, shape.clip_rect)),
            _ => None,
        })
        .collect();

    assert_eq!(shapes.len(), 1, "expected one painted wrapped text shape");

    let (text, clip) = shapes[0];

    assert!(text.galley.rows.len() > 4, "test must produce multiple wrapped lines");

    assert!(text.galley.size().y > cell.height(), "wrapped text must exceed the fixed row height");

    assert!(clip.top() >= cell.top() - 0.5 && clip.bottom() <= cell.bottom() + 0.5, "text clip must stay within B3: {clip:?} vs {cell:?}");

    let mut full_rows_visible = 0;

    for (index, row) in text.galley.rows.iter().enumerate() {
        let top = text.pos.y + row.pos.y + row.visuals.mesh_bounds.top();
        let bottom = text.pos.y + row.pos.y + row.visuals.mesh_bounds.bottom();
        let full_height = bottom - top;

        let visible_height = (bottom.min(clip.bottom()) - top.max(clip.top())).max(0.0);

        let partly_visible = visible_height > 0.5 && visible_height < full_height - 0.5;

        assert!(
            !partly_visible,
            "wrapped line {} is partially visible: \
             line=[{top:.2}, {bottom:.2}], clip={clip:?}",
            index + 1
        );

        if visible_height >= full_height - 0.5 {
            full_rows_visible += 1;
        }
    }

    assert!(full_rows_visible >= 2, "the clipping fix must still show complete text lines");
}

/// Issue #2752: a row shorter than a text line must not
/// render a fragment of wrapped text.
#[test]
fn wrapped_text_in_tiny_row_has_no_partial_lines() {
    const TEXT: &str = "This wrapped text should not be partly painted.";

    let h = harness(|s| {
        s.execute("home.columnWidth", json!({"cols": "B:B", "chars": 12})).unwrap();

        s.execute("cell.set", json!({"cell": "B3", "input": TEXT})).unwrap();

        s.execute("home.wrapText", json!({"range": "B3", "on": true})).unwrap();

        s.execute("home.formatCells", json!({"range": "B3", "style": {"align": {"v": "Top"}}})).unwrap();

        s.execute("home.rowHeight", json!({"rows": "3:3", "height": 5})).unwrap();
    });

    let cell = cell_rect(&h, "B3");

    let shapes: Vec<_> = h
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Text(t) if t.galley.job.text == TEXT => Some((t, shape.clip_rect)),
            _ => None,
        })
        .collect();

    assert_eq!(shapes.len(), 1, "expected the wrapped text shape");

    let (text, clip) = shapes[0];

    assert!(text.galley.rows.len() > 1, "text must wrap into multiple lines");

    assert!(cell.height() < text.galley.rows[0].rect().height(), "test setup must produce a row shorter than one line");

    assert!(clip.top() >= cell.top() - 0.5 && clip.bottom() <= cell.bottom() + 0.5, "text clip must remain inside its cell");

    assert!(clip.height() <= 0.5, "no partial line should be visible: clip={clip:?}");
}

/// A single wrapped line whose glyphs fit its row must stay visible
/// even when its logical line box crosses the row bottom.
#[test]
fn single_line_wrapped_top_text_visible_in_short_row() {
    const TEXT: &str = "Short text";

    // Measure the line in a tall row first: top-aligned text sits at the
    // same offset from the cell top whatever the row height, so a height
    // between the glyph bottom and the logical line bottom can be picked
    // from the measurement instead of guessing font metrics.
    let probe = harness(|s| {
        s.execute("home.columnWidth", json!({"cols": "B:B", "chars": 30})).unwrap();
        s.execute("cell.set", json!({"cell": "B3", "input": TEXT})).unwrap();
        s.execute("home.wrapText", json!({"range": "B3", "on": true})).unwrap();
        s.execute("home.formatCells", json!({"range": "B3", "style": {"align": {"v": "Top"}}})).unwrap();
        s.execute("home.rowHeight", json!({"rows": "3:3", "height": 80})).unwrap();
    });

    let probe_cell = cell_rect(&probe, "B3");
    let (logical_offset, visual_offset, z) = {
        let shapes: Vec<_> = probe
            .output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(t) if t.galley.job.text == TEXT => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(shapes.len(), 1, "expected the wrapped text shape");
        let text = shapes[0];
        assert_eq!(text.galley.rows.len(), 1, "text must stay on one line");
        let zoom = {
            let app = probe.state();
            let sheet = app.session.active().unwrap().wb.active().unwrap();
            Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll).z
        };
        (text.pos.y + text.galley.rows[0].rect().bottom() - probe_cell.top(), text.visual_bounding_rect().bottom() - probe_cell.top(), zoom)
    };

    assert!(
        logical_offset > visual_offset + 0.2,
        "test setup must leave a row height between glyphs and line box: logical={logical_offset:.2}, visual={visual_offset:.2}"
    );

    let row_height = ((logical_offset + visual_offset) / 2.0 / z) as f64;

    let h = harness(|s| {
        s.execute("home.columnWidth", json!({"cols": "B:B", "chars": 30})).unwrap();
        s.execute("cell.set", json!({"cell": "B3", "input": TEXT})).unwrap();
        s.execute("home.wrapText", json!({"range": "B3", "on": true})).unwrap();
        s.execute("home.formatCells", json!({"range": "B3", "style": {"align": {"v": "Top"}}})).unwrap();
        // Apply the custom height last so AutoFit cannot expand the row.
        s.execute("home.rowHeight", json!({"rows": "3:3", "height": row_height})).unwrap();
    });

    let cell = cell_rect(&h, "B3");

    let shapes: Vec<_> = h
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Text(t) if t.galley.job.text == TEXT => Some((t, shape.clip_rect)),
            _ => None,
        })
        .collect();

    assert_eq!(shapes.len(), 1, "expected the wrapped text shape");

    let (text, clip) = shapes[0];

    assert_eq!(text.galley.rows.len(), 1, "text must stay on one line");

    let logical_bottom = text.pos.y + text.galley.rows[0].rect().bottom();
    let visual_bottom = text.visual_bounding_rect().bottom();

    assert!(
        logical_bottom > cell.bottom() + 0.01,
        "test setup must cross the cell bottom with the line box: logical={logical_bottom:.2}, cell={cell:?}"
    );

    assert!(visual_bottom <= cell.bottom() + 0.01, "test setup must fit the glyphs inside the cell: visual={visual_bottom:.2}, cell={cell:?}");

    let visible = text.visual_bounding_rect().intersect(clip);

    assert!(
        visible.height() > 0.5,
        "single-line top-aligned wrapped text whose glyphs fit must be visible: visible={visible:?}, clip={clip:?}, cell={cell:?}"
    );
}

/// Words with descenders have glyph bottoms equal to their line-box
/// bottom, so a row shorter than the line box must still show them.
#[test]
fn single_line_wrapped_top_text_with_descenders_visible_in_short_row() {
    for text_value in ["Living", "Sample", "Row height"] {
        let build = |height: f64| {
            harness(|s| {
                s.execute("home.columnWidth", json!({"cols": "B:B", "chars": 30})).unwrap();
                s.execute("cell.set", json!({"cell": "B3", "input": text_value})).unwrap();
                s.execute("home.wrapText", json!({"range": "B3", "on": true})).unwrap();
                s.execute("home.formatCells", json!({"range": "B3", "style": {"align": {"v": "Top"}}})).unwrap();
                s.execute("home.rowHeight", json!({"rows": "3:3", "height": height})).unwrap();
            })
        };

        let probe = build(80.0);
        let probe_cell = cell_rect(&probe, "B3");
        let (logical_offset, z) = {
            let text = probe
                .output()
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Text(t) if t.galley.job.text == text_value => Some(t.clone()),
                    _ => None,
                })
                .expect("expected the wrapped text shape");
            assert_eq!(text.galley.rows.len(), 1, "text must stay on one line");
            let app = probe.state();
            let sheet = app.session.active().unwrap().wb.active().unwrap();
            let z = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll).z;
            (text.pos.y + text.galley.rows[0].rect().bottom() - probe_cell.top(), z)
        };

        // 90% of the way down the line box.
        let row_height = (logical_offset * 0.9 / z) as f64;
        let h = build(row_height);
        let cell = cell_rect(&h, "B3");

        let (text, clip) = h
            .output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(t) if t.galley.job.text == text_value => Some((t.clone(), shape.clip_rect)),
                _ => None,
            })
            .expect("expected the wrapped text shape");

        assert_eq!(text.galley.rows.len(), 1, "{text_value}: text must stay on one line");
        assert!(
            text.pos.y + text.galley.rows[0].rect().bottom() > cell.bottom() + 0.01,
            "{text_value}: test setup must cross the cell bottom with the line box, cell={cell:?}"
        );
        assert!(
            clip.top() >= cell.top() - 0.5 && clip.bottom() <= cell.bottom() + 0.5,
            "{text_value}: clip must stay inside its cell: clip={clip:?}"
        );
        let visible = text.visual_bounding_rect().intersect(clip);
        assert!(visible.height() > 0.5, "{text_value}: text must be visible: visible={visible:?}, clip={clip:?}, cell={cell:?}");
    }
}

/// The shape that paints `text` in the column of `cell`, and the rect it is clipped to.
fn painted_in(h: &Harness, cell: &str, text: &str) -> (egui::epaint::TextShape, Rect) {
    let column = cell_rect(h, cell).x_range();
    h.output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == text && column.contains(t.pos.x) => Some((t.clone(), s.clip_rect)),
            _ => None,
        })
        .expect("the cell's text is painted")
}

/// Give row 3 a height of `points` on the screen, whatever the display scale, and draw it.
fn set_row_3_height(h: &mut Harness, points: f32) {
    let app = h.state_mut();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let z = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll).z;
    app.run("home.rowHeight", json!({"rows": "3:3", "height": points / z})).unwrap();
    h.run_steps(4);
}

/// Several wrapped lines have no complete line to fall back on either when
/// not even the first one's line box fits. That line shows while the
/// baseline of its letters is inside the cell, and nothing of the second.
#[test]
fn first_wrapped_line_visible_in_row_lower_than_its_line_box() {
    const TEXT: &str = "Boxes for the quay\nand jugs for the gym";

    let mut h = harness(|s| {
        s.execute("home.columnWidth", json!({"cols": "B:B", "chars": 30})).unwrap();
        s.execute("cell.set", json!({"cell": "B3", "input": TEXT})).unwrap();
        s.execute("home.wrapText", json!({"range": "B3", "on": true})).unwrap();
        s.execute("home.formatCells", json!({"range": "B3", "style": {"align": {"v": "Top"}}})).unwrap();
    });

    // 90% of the way down the first line box is below the baseline.
    let (text, _) = painted_in(&h, "B3", TEXT);
    let line_bottom = text.pos.y + text.galley.rows[0].rect().bottom() - cell_rect(&h, "B3").top();
    set_row_3_height(&mut h, line_bottom * 0.9);

    let cell = cell_rect(&h, "B3");
    let (text, clip) = painted_in(&h, "B3", TEXT);
    let [first, second] = text.galley.rows.as_slice() else { panic!("text must be two lines") };
    assert!(text.pos.y + first.rect().bottom() > cell.bottom() + 0.01, "test setup must cross the cell bottom with the first line box");

    let baseline = text.pos.y + first.pos.y + first.glyphs[0].pos.y;
    let first_top = text.pos.y + first.pos.y + first.visuals.mesh_bounds.top();
    let second_top = text.pos.y + second.pos.y + second.visuals.mesh_bounds.top();
    assert!(clip.top() <= first_top && clip.bottom() >= baseline, "the first line's letters must be visible: clip={clip:?}, baseline={baseline:.2}");
    assert!(clip.bottom() <= second_top, "nothing of the second line may be visible: clip={clip:?}, second line from {second_top:.2}");
}

/// A centered fallback can sit above or below the letters it shares a line with.
/// Moving it to the front must not change when the line becomes visible.
#[test]
fn first_wrapped_line_clips_at_the_letters_baseline_even_with_a_leading_symbol() {
    const ALONE: &str = "😀\nNext";
    const LEADING: &str = "😀Hello\nNext";
    const TRAILING: &str = "Hello😀\nNext";
    let mut h = harness(|s| {
        s.execute("home.columnWidth", json!({"cols": "A:C", "chars": 30})).unwrap();
        s.execute("range.setValues", json!({"range": "A3:C3", "values": [[ALONE, LEADING, TRAILING]]})).unwrap();
        let style = json!({"font": {"name": "Monospace", "size": 24}, "align": {"wrap": true, "v": "Top"}});
        s.execute("home.formatCells", json!({"range": "A3:C3", "style": style})).unwrap();
    });

    // With no letters on the first line, the symbol's own baseline still counts.
    let (probe, _) = painted_in(&h, "A3", ALONE);
    let first = &probe.galley.rows[0];
    let baseline = first.pos.y + first.glyphs[0].pos.y;
    let height = probe.pos.y + (baseline + first.rect().bottom()) / 2.0 - cell_rect(&h, "A3").top();
    set_row_3_height(&mut h, height);
    let (text, clip) = painted_in(&h, "A3", ALONE);
    let [row, _] = text.galley.rows.as_slice() else { panic!("expected two lines") };
    let [symbol] = row.glyphs.as_slice() else { panic!("expected a single symbol") };
    assert_eq!(symbol.font_face_align, egui::epaint::text::FallbackAlign::Center);
    assert_ne!((symbol.font_face_ascent, symbol.font_face_height), (symbol.font_ascent, symbol.font_height));
    let y = text.pos.y + row.pos.y + symbol.pos.y;
    let edge = cell_rect(&h, "A3").bottom();
    assert!(y <= edge && edge + 0.01 < text.pos.y + row.rect().bottom());
    assert!(clip.top() <= y && y <= clip.bottom() && clip.bottom() <= edge, "A3: symbol={y}, clip={clip:?}");

    let (probe, _) = painted_in(&h, "B3", LEADING);
    let first = &probe.galley.rows[0];
    let symbol = &first.glyphs[0];
    let letter = &first.glyphs[1];
    assert_eq!(symbol.chr, '😀');
    assert_eq!(symbol.font_face_align, egui::epaint::text::FallbackAlign::Center);
    assert_ne!((symbol.font_face_ascent, symbol.font_face_height), (symbol.font_ascent, symbol.font_height));
    assert_eq!(letter.chr, 'H');
    assert_eq!((letter.font_face_ascent, letter.font_face_height), (letter.font_ascent, letter.font_height));
    let baseline = probe.pos.y + first.pos.y + letter.pos.y - cell_rect(&h, "B3").top();
    let offset = symbol.pos.y - letter.pos.y;
    assert!(offset.abs() > 0.0, "the symbol must sit off the primary baseline");

    // Put the edge halfway between the two baselines, then the same distance on the other side of H.
    for delta in [offset / 2.0, -offset / 2.0] {
        let height = baseline + delta;
        let visible = delta > 0.0;
        set_row_3_height(&mut h, height);
        for (cell, value) in [("C3", TRAILING), ("B3", LEADING)] {
            let rect = cell_rect(&h, cell);
            let (text, clip) = painted_in(&h, cell, value);
            let [row, _] = text.galley.rows.as_slice() else { panic!("expected two lines") };
            let primary = row.glyphs.iter().find(|g| g.chr == 'H').unwrap();
            let y = text.pos.y + row.pos.y + primary.pos.y;
            let symbol_y = text.pos.y + row.pos.y + row.glyphs.iter().find(|g| g.chr == '😀').unwrap().pos.y;
            assert!(text.pos.y + row.rect().bottom() > rect.bottom() + 0.01, "the first line box must not fit");
            assert_eq!(y <= rect.bottom(), visible, "{cell}: baseline={y}, cell={rect:?}");
            assert_eq!(symbol_y <= rect.bottom(), offset < 0.0, "{cell}: symbol={symbol_y}, cell={rect:?}");
            assert_eq!(clip.is_positive(), visible, "{cell}: baseline={y}, symbol={symbol_y}, cell={rect:?}, clip={clip:?}");
            if visible {
                assert!(clip.top() <= y && y <= clip.bottom() && clip.bottom() <= rect.bottom());
            }
        }
    }
}

const JOLLY: &str = "Jolly gypsy";

/// Row 3 is lower than the line box of its text. Besides the grid's insets
/// it holds `held` of the letters' height; the box has blank room besides.
/// A3 and D3 are aligned to the bottom, B3 to the centre and C3 to the top;
/// D3 has no descenders. Fonts differ in how much of the blank room is over
/// the letters and how much is under them: `raised` draws the letters
/// higher in the line by that share of the font size.
fn harness_with_low_row(held: f32, raised: f32) -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.columnWidth", json!({"cols": "A:D", "width": 250})).unwrap();
    s.execute("range.setValues", json!({"range": "A3:D3", "values": [[JOLLY, JOLLY, JOLLY, "Cave"]]})).unwrap();
    for (cell, v) in [("A3", "Bottom"), ("B3", "Center"), ("C3", "Top"), ("D3", "Bottom")] {
        s.execute("home.formatCells", json!({"range": cell, "style": {"font": {"size": 36}, "align": {"v": v}}})).unwrap();
    }
    s.execute("home.rowHeight", json!({"rows": "3:3", "height": 200})).unwrap();
    let builder = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).with_context_setup(move |ctx| {
        gridcraft_ui_egui::framework::install_headless(ctx);
        let mut fonts = gridcraft_ui_egui::theme::pinned_font_definitions();
        for font in fonts.font_data.values_mut() {
            std::sync::Arc::make_mut(font).tweak.y_offset_factor = -raised;
        }
        craft_ui::fonts::load(ctx, fonts);
        gridcraft_ui_egui::theme::apply(ctx, false);
    });
    let mut h = crate::common::harness_with(builder, crate::common::app(s), 4);

    let (tall, _) = painted_in(&h, "A3", JOLLY);
    let height = tall.visual_bounding_rect().height() * held + 2.0;
    assert!(height < tall.galley.rows[0].rect().height(), "test setup must make the row lower than the line box");
    set_row_3_height(&mut h, height);
    h
}

/// A row that holds the letters shows them whole. Neither the top inset nor
/// the whole line box at the bottom is the place for that: the first would
/// cut the descenders, the second the tops of the letters.
#[test]
fn bottom_and_centre_aligned_letters_are_whole_in_row_lower_than_their_line_box() {
    let h = harness_with_low_row(1.0, 0.08);
    let cell = cell_rect(&h, "A3");
    let [bottom, centre, top] = ["A3", "B3", "C3"].map(|cell| painted_in(&h, cell, JOLLY).0);
    let box_at_bottom = cell.bottom() - bottom.galley.rows[0].rect().height();
    assert!(top.visual_bounding_rect().bottom() > cell.bottom(), "test setup must cut the descenders at the top inset");
    assert!(box_at_bottom + bottom.galley.mesh_bounds.top() < cell.top(), "test setup must cut the tops with the line box at the bottom");

    for (align, text) in [("bottom", bottom), ("centre", centre)] {
        let letters = text.visual_bounding_rect();
        assert!(letters.top() >= cell.top() && letters.bottom() <= cell.bottom(), "{align}: letters={letters:?}, cell={cell:?}");
    }
}

/// A row too low for the letters cuts them on the side that their alignment
/// leaves: the tops at the bottom, the descenders at the top, both between.
#[test]
fn row_lower_than_the_letters_cuts_the_side_away_from_their_alignment() {
    let h = harness_with_low_row(0.6, 0.0);
    let cell = cell_rect(&h, "A3");
    let cut = ["A3", "B3", "C3"].map(|c| {
        let letters = painted_in(&h, c, JOLLY).0.visual_bounding_rect();
        (letters.top() < cell.top(), letters.bottom() > cell.bottom())
    });
    assert_eq!(cut, [(true, false), (true, true), (false, true)], "(tops, descenders) cut for bottom, centre and top");
}

/// The place of a line goes by its font, not by the letters it happens to
/// have, so that the cells of a row keep one baseline.
#[test]
fn text_without_descenders_shares_the_baseline_in_row_lower_than_its_line_box() {
    let h = harness_with_low_row(1.0, 0.0);
    let [with, without] = [("A3", JOLLY), ("D3", "Cave")].map(|(cell, text)| painted_in(&h, cell, text).0.pos.y);
    assert!((with - without).abs() < 0.01, "with descenders={with:.2}, without={without:.2}");
}

/// Issue #2752: the viewport bottom can cut through a line
/// that otherwise fits fully inside a wrapped cell.
#[test]
fn wrapped_text_clipping_survives_partial_vertical_scroll() {
    let text = "Wrapped text must stay within both the worksheet cell \
        and the viewport during vertical scrolling. "
        .repeat(40);

    let mut h = harness_with_size(egui::vec2(1200.0, 520.0), |s| {
        s.execute("home.columnWidth", json!({"cols": "B:B", "chars": 12})).unwrap();
        s.execute("cell.set", json!({"cell": "B3", "input": text})).unwrap();
        s.execute("home.wrapText", json!({"range": "B3", "on": true})).unwrap();
        s.execute("home.formatCells", json!({"range": "B3", "style": {"align": {"v": "Top"}}})).unwrap();
        s.execute("home.rowHeight", json!({"rows": "3:3", "height": 350})).unwrap();
    });

    let initial_cell = cell_rect(&h, "B3");

    let (target_center, zoom) = {
        let app = h.state();
        let sheet = app.session.active().unwrap().wb.active().unwrap();
        let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);

        let shapes: Vec<_> = h
            .output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(t) if t.galley.job.text == text => Some(t),
                _ => None,
            })
            .collect();

        assert_eq!(shapes.len(), 1, "expected wrapped B3 text");

        let painted = shapes[0];

        let center = painted
            .galley
            .rows
            .iter()
            .map(|row| {
                let top = painted.pos.y + row.rect().top();
                let bottom = painted.pos.y + row.rect().bottom();
                (top, bottom)
            })
            .find(|(top, bottom)| {
                let center = (top + bottom) / 2.0;
                center > geo.cells.bottom() + 32.0 && *bottom < initial_cell.bottom() - 1.0
            })
            .map(|(top, bottom)| (top + bottom) / 2.0)
            .expect("fixture must provide a cell-fitting line below the viewport");

        (center, geo.z)
    };

    let viewport_bottom_before_scroll = {
        let app = h.state();
        let sheet = app.session.active().unwrap().wb.active().unwrap();
        let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
        geo.cells.bottom()
    };

    {
        let app = h.state_mut();
        app.view_mut().unwrap().scroll.y = (target_center - viewport_bottom_before_scroll) / zoom;
    }

    h.run_steps(4);

    let cell = cell_rect(&h, "B3");

    let (viewport, scroll_zoom) = {
        let app = h.state();
        let sheet = app.session.active().unwrap().wb.active().unwrap();
        let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
        (geo.cells, geo.z)
    };

    assert!(scroll_zoom > 0.0);

    let shapes: Vec<_> = h
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Text(t) if t.galley.job.text == text => Some((t, shape.clip_rect)),
            _ => None,
        })
        .collect();

    assert_eq!(shapes.len(), 1, "B3 must remain painted");

    let (painted, clip) = shapes[0];

    assert!(clip.top() >= viewport.top() - 0.5, "clip exceeds viewport top: {clip:?} vs {viewport:?}");

    assert!(clip.bottom() <= viewport.bottom() + 0.5, "clip exceeds viewport bottom: {clip:?} vs {viewport:?}");

    assert!(clip.bottom() <= cell.bottom() + 0.5, "clip exceeds cell bottom: {clip:?} vs {cell:?}");

    let full_line_bottoms: Vec<f32> =
        painted.galley.rows.iter().map(|row| painted.pos.y + row.rect().bottom()).filter(|bottom| *bottom <= cell.bottom() + 0.01).collect();

    let cell_line_bottom = full_line_bottoms.last().copied().expect("at least one line must fit within B3");

    assert!(
        painted.galley.rows.iter().any(|row| {
            let top = painted.pos.y + row.rect().top();
            let bottom = painted.pos.y + row.rect().bottom();

            top + 0.5 < viewport.bottom() && viewport.bottom() < bottom - 0.5 && bottom <= cell.bottom() + 0.01
        }),
        "viewport bottom must cross a line that fits B3: \
         viewport={viewport:?}, cell={cell:?}"
    );

    let expected_bottom = viewport.bottom().min(cell_line_bottom);

    assert!(
        (clip.bottom() - expected_bottom).abs() <= 0.5,
        "clip must respect viewport and complete-line limits: \
         clip={clip:?}, expected={expected_bottom:.2}"
    );
}

/// Issue #2544: text in a frozen column keeps its whole cell while the other columns scroll.
#[test]
fn frozen_column_text_keeps_its_cell_when_scrolled() {
    let mut h = harness(|s| {
        s.execute("cell.set", json!({"cell": "A1", "input": LEFT})).unwrap();
        s.execute("cell.set", json!({"cell": "C1", "input": "v"})).unwrap();
        s.execute("view.freezeFirstColumn", json!({})).unwrap();
    });
    for col in [1, 2, 3, 8] {
        scroll_to_col(&mut h, col);
        let a1 = cell_rect(&h, "A1");
        let clips = text_clips(&h, LEFT);
        assert_eq!(clips.len(), 1, "A1 is drawn once: {clips:?}");
        assert!(
            (clips[0].left() - a1.left()).abs() <= 0.5 && (clips[0].right() - a1.right()).abs() <= 0.5,
            "A1's text spans A1 at column {col}: {clips:?} vs {a1:?}"
        );
        let visible = text_visible_rects(&h, LEFT);
        assert!(visible.len() == 1 && visible[0].is_positive(), "A1's text shows inside its clip at column {col}: {visible:?}");
    }
}

/// Issue #2544: with two frozen columns, A1's text keeps overflowing across the whole of empty B1.
#[test]
fn frozen_text_overflows_to_the_freeze_line_when_scrolled() {
    let mut h = harness(|s| {
        s.execute("cell.set", json!({"cell": "A1", "input": LEFT})).unwrap();
        s.execute("view.freezePanes", json!({"cell": "C1"})).unwrap();
    });
    for col in [2, 3, 4, 10] {
        scroll_to_col(&mut h, col);
        let (a1, b1) = (cell_rect(&h, "A1"), cell_rect(&h, "B1"));
        let clips = text_clips(&h, LEFT);
        assert_eq!(clips.len(), 1, "A1 is drawn once: {clips:?}");
        assert!(
            (clips[0].left() - a1.left()).abs() <= 0.5 && (clips[0].right() - b1.right()).abs() <= 0.5,
            "A1's text spans A1:B1 at column {col}: {clips:?} vs {a1:?} {b1:?}"
        );
    }
}

/// Issue #2544: the frozen columns' gridlines reach the freeze line, and none is drawn inside
/// them at a scrolled column's edge.
#[test]
fn frozen_column_gridlines_stay_put_when_scrolled() {
    let mut h = harness(|s| {
        s.execute("view.freezePanes", json!({"cell": "C1"})).unwrap();
    });
    scroll_to_col(&mut h, 6);
    let (a5, b5) = (cell_rect(&h, "A5"), cell_rect(&h, "B5"));
    let frozen = |s: &egui::epaint::ClippedShape| s.clip_rect.right() <= b5.right() + 0.5 && s.clip_rect.left() <= a5.left();
    let segments: Vec<[egui::Pos2; 2]> = h
        .output()
        .shapes
        .iter()
        .filter(|s| frozen(s))
        .filter_map(|s| match &s.shape {
            Shape::LineSegment { points, .. } => Some(*points),
            _ => None,
        })
        .collect();
    let row5 = segments.iter().find(|p| (p[0].y - (a5.top() - 0.5).round()).abs() <= 1.0 && p[0].y == p[1].y);
    assert!(row5.is_some_and(|p| p[1].x >= b5.right() - 1.0), "row 5's gridline reaches the freeze line: {row5:?} vs {b5:?}");
    let verticals: Vec<f32> = segments.iter().filter(|p| p[0].x == p[1].x && p[0].y < b5.bottom()).map(|p| p[0].x).collect();
    let expected = [a5.left(), a5.right(), b5.right()].map(|x| x.round() - 0.5);
    assert!(verticals.iter().all(|x| expected.iter().any(|e| (x - e).abs() <= 0.5)), "only A and B's edges: {verticals:?} vs {expected:?}");
}
