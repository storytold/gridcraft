//! Border menu and dialog behavior through real egui controls.

use egui::{Color32, Shape, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_engine::model::{BorderLine, BorderStyle, Borders, Color};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

fn harness() -> egui_kittest::Harness<'static, SheetApp> {
    harness_at_scale(1.0)
}

fn harness_at_scale(pixels_per_point: f32) -> egui_kittest::Harness<'static, SheetApp> {
    let mut session = Session::new();
    session.new_workbook();
    session.run("range.setValues", json!({"range": "A1", "values": [[1, 2], [3, 4]]})).unwrap();
    session.run("selection.set", json!({"range": "A1:B2"})).unwrap();
    let mut h = crate::common::builder().with_size(vec2(1200.0, 800.0)).with_pixels_per_point(pixels_per_point).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(6);
    h
}

fn borders(h: &egui_kittest::Harness<'static, SheetApp>, cell: &str) -> Borders {
    let doc = h.state().session.active().unwrap();
    let sheet = doc.wb.active().unwrap();
    doc.wb.styles.get(sheet.style_id(CellRef::parse(cell).unwrap())).borders
}

#[test]
fn worksheet_double_edges_keep_a_tight_gap_without_changing_thin_or_diagonal_strokes() {
    for (pixels_per_point, sheet_zoom, distance_px) in [(1.0, 100, 2.0), (1.0, 75, 2.0), (1.25, 75, 3.0), (0.75, 100, 2.0), (2.0, 100, 4.0)] {
        let mut h = harness_at_scale(pixels_per_point);
        for (range, preset, style, color) in [
            ("A1", "bottom", "double", "#C81E1E"),
            ("B2", "left", "double", "#C81E1E"),
            ("C3", "bottom", "thin", "#15632A"),
            ("D4", "diagonalDown", "double", "#523AAB"),
        ] {
            h.state_mut().run("home.borders", json!({"range": range, "preset": preset, "style": style, "color": color})).unwrap();
        }
        h.state_mut().run("view.zoom", json!({"percent": sheet_zoom})).unwrap();
        h.state_mut().run("selection.set", json!({"range": "H10"})).unwrap();
        h.run_steps(6);
        assert_eq!(h.output().pixels_per_point, pixels_per_point);
        assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().zoom, sheet_zoom);

        let segments = |color| {
            h.output()
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::LineSegment { points, stroke } if stroke.color == color => Some((*points, stroke.width)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        let mut horizontal = Vec::new();
        let mut vertical = Vec::new();
        for ([a, b], width) in segments(Color32::from_rgb(0xC8, 0x1E, 0x1E)) {
            assert_eq!(width, 1.0);
            if a.y == b.y {
                horizontal.push(a.y);
            } else {
                assert_eq!(a.x, b.x);
                vertical.push(a.x);
            }
        }
        for edges in [horizontal, vertical] {
            assert_eq!(edges.len(), 2);
            let actual_px = (edges[0] - edges[1]).abs() * pixels_per_point;
            assert!((actual_px - distance_px).abs() < 0.001, "center distance {actual_px} at {pixels_per_point} px/pt and {sheet_zoom}% zoom");
        }

        let thin = segments(Color32::from_rgb(0x15, 0x63, 0x2A));
        assert_eq!(thin.len(), 1);
        assert_eq!(thin[0].1, 1.0);

        let diagonal = segments(Color32::from_rgb(0x52, 0x3A, 0xAB));
        assert_eq!(diagonal.len(), 2);
        assert!(diagonal.iter().all(|([a, b], width)| a.x != b.x && a.y != b.y && *width == 1.0));
        let (first, second) = (diagonal[0].0[0], diagonal[1].0[0]);
        assert!(((first.x - second.x).abs() - 3.0).abs() < 0.001);
        assert_eq!(first.y, second.y);
    }
}

#[test]
fn diagram_menu_applies_left_right_inside_and_outside_then_undoes() {
    for label in ["Left Border", "Right Border", "Inside Borders", "Outside Borders"] {
        let mut h = harness();
        h.get_by_label("Border presets").click();
        h.run_steps(6);
        h.get_by_label(label).click();
        h.run_steps(6);
        let a = borders(&h, "A1");
        let b = borders(&h, "B2");
        match label {
            "Left Border" => {
                assert_eq!(a.left.style, BorderStyle::Thin);
                assert!(a.right.is_none() && b.left.is_none() && b.right.is_none());
            }
            "Right Border" => {
                assert_eq!(b.right.style, BorderStyle::Thin);
                assert!(a.left.is_none() && a.right.is_none() && b.left.is_none());
            }
            "Inside Borders" => {
                assert_eq!(a.right.style, BorderStyle::Thin);
                assert_eq!(a.bottom.style, BorderStyle::Thin);
                assert_eq!(b.left.style, BorderStyle::Thin);
                assert_eq!(b.top.style, BorderStyle::Thin);
                assert!(a.left.is_none() && a.top.is_none() && b.right.is_none() && b.bottom.is_none());
            }
            _ => {
                assert_eq!(a.left.style, BorderStyle::Thin);
                assert_eq!(a.top.style, BorderStyle::Thin);
                assert_eq!(b.right.style, BorderStyle::Thin);
                assert_eq!(b.bottom.style, BorderStyle::Thin);
                assert!(a.right.is_none() && a.bottom.is_none() && b.left.is_none() && b.top.is_none());
            }
        }
        let sheet = h.state().session.active().unwrap().wb.active().unwrap();
        assert_eq!(sheet.value(CellRef::new(0, 0)), Value::Number(1.0));
        assert_eq!(sheet.value(CellRef::new(1, 1)), Value::Number(4.0));
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(borders(&h, "A1"), Borders::default());
        assert_eq!(borders(&h, "B2"), Borders::default());
    }
}

fn colored_borders() -> Borders {
    let line = |color| BorderLine { style: BorderStyle::Thin, color: Color::Rgb(color) };
    Borders {
        top: line(0xab192d),
        bottom: line(0x174faa),
        left: line(0x16864d),
        right: line(0x985213),
        diag_down: line(0x7c2ba2),
        diag_up: line(0x248088),
    }
}

fn preview_lines(h: &egui_kittest::Harness<'static, SheetApp>, color: Color32) -> usize {
    let preview = h.get_by_label("Border preview").rect();
    h.output()
        .shapes
        .iter()
        .filter(|shape| match &shape.shape {
            Shape::LineSegment { points, stroke } => stroke.color == color && points.iter().all(|p| preview.contains(*p)),
            _ => false,
        })
        .count()
}

#[test]
fn border_preview_uses_the_colored_draft_until_ok_and_cancel_discards_it() {
    let mut h = harness();
    let original = colored_borders();
    h.state_mut().run("home.formatCells", json!({"style": {"borders": original}})).unwrap();
    h.state_mut().open_dialog("formatCells", json!({"tab": "Border"}));
    h.run_steps(6);
    for line in [original.top, original.bottom, original.left, original.right, original.diag_down, original.diag_up] {
        let [r, g, b] = line.color.resolve(&Default::default()).unwrap();
        assert_eq!(preview_lines(&h, Color32::from_rgb(r, g, b)), 1);
    }
    h.get_by_label("Top double").click();
    h.run_steps(6);
    assert_eq!(borders(&h, "A1"), original);
    assert_eq!(preview_lines(&h, Color32::from_rgb(0xab, 0x19, 0x2d)), 2);
    h.get_by_label(" Cancel ").click();
    h.run_steps(6);
    assert!(h.state().dialog.is_none());
    assert_eq!(borders(&h, "A1"), original);
    h.state_mut().open_dialog("formatCells", json!({"tab": "Border"}));
    h.run_steps(6);
    h.get_by_label("Top double").click();
    h.run_steps(6);
    h.get_by_label("   OK   ").click();
    h.run_steps(6);
    assert!(h.state().dialog.is_none());
    assert_eq!(borders(&h, "A1").top.style, BorderStyle::Double);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(borders(&h, "A1"), original);
}

/// Opens Format Cells on its Border tab, clicks `buttons` and then OK.
fn format_borders(h: &mut egui_kittest::Harness<'static, SheetApp>, range: &str, buttons: &[&str]) {
    h.state_mut().run("selection.set", json!({"range": range})).unwrap();
    h.state_mut().open_dialog("formatCells", json!({"tab": "Border"}));
    h.run_steps(6);
    for button in buttons.iter().chain(&["   OK   "]) {
        h.get_by_label(button).click();
        h.run_steps(6);
    }
    assert!(h.state().dialog.is_none());
}

/// Which of a cell's top, bottom, left and right sides carry a line.
fn sides(h: &egui_kittest::Harness<'static, SheetApp>, cell: &str) -> [bool; 4] {
    let b = borders(h, cell);
    [b.top, b.bottom, b.left, b.right].map(|line| !line.is_none())
}

/// #3230: Outline drew all four sides of every selected cell.
#[test]
fn format_cells_outline_goes_around_the_selection() {
    let mut h = harness();
    format_borders(&mut h, "B2:D4", &["Outline"]);
    assert_eq!(sides(&h, "C3"), [false; 4]);
    assert_eq!(sides(&h, "B2"), [true, false, true, false]);
    assert_eq!(sides(&h, "D4"), [false, true, false, true]);
    // The active cell, B2, already has a top and a left line; only the side clicked now changes.
    format_borders(&mut h, "B2:D4", &["Bottom double"]);
    assert_eq!(sides(&h, "C3"), [false; 4]);
    assert_eq!(borders(&h, "C4").bottom.style, BorderStyle::Double);
    assert_eq!(borders(&h, "D2").right.style, BorderStyle::Thin, "the outline's other sides stay");
}

#[test]
fn format_cells_outline_is_drawn_even_where_the_active_cell_already_has_it() {
    let mut h = harness();
    h.state_mut().run("home.borders", json!({"range": "B2", "preset": "outside"})).unwrap();
    format_borders(&mut h, "B2:D4", &["Outline"]);
    assert_eq!(sides(&h, "D4"), [false, true, false, true]);
}

#[test]
fn format_cells_none_clears_the_lines_inside_the_selection_too() {
    let mut h = harness();
    h.state_mut().run("home.borders", json!({"range": "B2:D4", "preset": "all"})).unwrap();
    format_borders(&mut h, "B2:D4", &["Outline", "None"]);
    for cell in ["B2", "C3", "D4"] {
        assert_eq!(sides(&h, cell), [false; 4], "{cell}");
    }
    h.state_mut().run("home.borders", json!({"range": "B2:D4", "preset": "all"})).unwrap();
    format_borders(&mut h, "B2:D4", &["None", "Outline"]);
    assert_eq!(sides(&h, "C3"), [false; 4]);
    assert_eq!(sides(&h, "B2"), [true, false, true, false]);
}

/// #376: a merged range's outline lives on the cells along each edge (the right edge on the last
/// column's cells, the bottom on the last row's), not on the anchor alone. All four sides are drawn.
#[test]
fn merged_range_draws_the_outline_from_its_edge_cells() {
    let mut h = harness();
    h.state_mut().run("home.borders", json!({"range": "B2:E5", "preset": "thickOutside", "color": "#C81E1E"})).unwrap();
    h.state_mut().run("home.mergeCells", json!({"range": "B2:E5"})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "H10"})).unwrap();
    h.run_steps(6);
    assert!(borders(&h, "B2").right.is_none(), "the anchor carries only the top and left edges");
    let red = Color32::from_rgb(0xC8, 0x1E, 0x1E);
    let segs: Vec<[egui::Pos2; 2]> = h
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::LineSegment { points, stroke } if stroke.color == red => Some(*points),
            _ => None,
        })
        .collect();
    let vertical = |s: &[egui::Pos2; 2]| (s[0].x - s[1].x).abs() < 0.5;
    let xs: Vec<f32> = segs.iter().filter(|s| vertical(s)).map(|s| s[0].x).collect();
    let ys: Vec<f32> = segs.iter().filter(|s| !vertical(s)).map(|s| s[0].y).collect();
    let (min_x, max_x) = xs.iter().fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
    let (min_y, max_y) = ys.iter().fold((f32::MAX, f32::MIN), |(a, b), y| (a.min(*y), b.max(*y)));
    // Left and right edges (four rows each), top and bottom edges (four columns each).
    assert_eq!(xs.iter().filter(|x| (**x - min_x).abs() < 0.5).count(), 4, "left edge");
    assert_eq!(xs.iter().filter(|x| (**x - max_x).abs() < 0.5).count(), 4, "right edge");
    assert_eq!(ys.iter().filter(|y| (**y - min_y).abs() < 0.5).count(), 4, "top edge");
    assert_eq!(ys.iter().filter(|y| (**y - max_y).abs() < 0.5).count(), 4, "bottom edge");
    assert!(max_x - min_x > 100.0 && max_y - min_y > 40.0, "the outline spans the whole merged area");
}

/// #2544: a merged range in frozen columns keeps its whole outline while the others scroll: the
/// bottom edge under its last column ends at that column's own right edge, the freeze line.
#[test]
fn frozen_merged_range_keeps_its_outline_when_scrolled() {
    let mut h = harness();
    h.state_mut().run("home.borders", json!({"range": "A2:B3", "preset": "thickOutside", "color": "#C81E1E"})).unwrap();
    h.state_mut().run("home.mergeCells", json!({"range": "A2:B3"})).unwrap();
    h.state_mut().run("view.freezePanes", json!({"cell": "C1"})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "H10"})).unwrap();
    h.state_mut().view_mut().unwrap().scroll.x = 300.0;
    h.run_steps(6);
    let freeze_x = {
        let app = h.state();
        let sheet = app.session.active().unwrap().wb.active().unwrap();
        let geo = gridcraft_ui_egui::grid::Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
        geo.cells.left() + geo.frozen_w
    };
    let red = Color32::from_rgb(0xC8, 0x1E, 0x1E);
    let right_ends: Vec<f32> = h
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::LineSegment { points, stroke } if stroke.color == red && (points[0].y - points[1].y).abs() < 0.5 => {
                Some(points[0].x.max(points[1].x))
            }
            _ => None,
        })
        .collect();
    assert_eq!(right_ends.len(), 4, "top and bottom edges, one segment per column: {right_ends:?}");
    assert_eq!(
        right_ends.iter().filter(|x| (**x - freeze_x).abs() < 1.0).count(),
        2,
        "B's segments end at the freeze line: {right_ends:?} vs {freeze_x}"
    );
}
