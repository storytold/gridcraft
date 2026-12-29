use std::collections::BTreeSet;

use gridcraft_model::{Sparkline, SparklineKind};
use serde_json::json;

use super::*;

fn s() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}
fn pdf_of(s: &mut Session, p: Json) -> (Vec<u8>, u64) {
    let r = s.execute("file.exportPdf", p).unwrap();
    let bytes = crate::io::base64_decode(r["base64"].as_str().unwrap()).unwrap();
    (bytes, r["pages"].as_u64().unwrap())
}
fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}
fn three_print_sheets() -> Session {
    let mut s = s();
    s.execute("home.insertSheet", json!({"name": "Second"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Third"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
    s.execute("pageLayout.printArea", json!({})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"sheet": "Third", "printArea": "D4:E5", "rowBreaks": [12], "colBreaks": ["G"]})).unwrap();
    s
}

#[test]
fn print_area_uses_the_qualified_sheet_and_survives_xlsx_reopen() {
    let mut s = three_print_sheets();
    let before_undo = s.doc().unwrap().undo.len();
    s.execute("pageLayout.printArea", json!({"range": "'Second'!$F$6:$G$7"})).unwrap();
    let d = s.doc().unwrap();
    assert_eq!(d.undo.len(), before_undo + 1);

    let check = |wb: &Workbook| {
        assert_eq!(wb.active_sheet(), 0, "setting another sheet's print area does not activate it");
        for (i, (name, area)) in [("Sheet1", "A1:B2"), ("Second", "F6:G7"), ("Third", "D4:E5")].into_iter().enumerate() {
            let sheet = wb.sheet(i).unwrap();
            assert_eq!(sheet.name, name);
            assert_eq!(sheet.print.print_area, RangeRef::parse(area), "{name}");
        }
        let third = &wb.sheet(2).unwrap().print;
        assert_eq!(third.row_breaks, [11]);
        assert_eq!(third.col_breaks, [6]);
    };
    check(&d.wb);
    let saved = s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    let bytes = crate::io::base64_decode(saved["base64"].as_str().unwrap()).unwrap();
    let (reopened, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    check(&reopened);

    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("xl/workbook.xml").unwrap(), &mut xml).unwrap();
    for (index, reference) in ["Sheet1!$A$1:$B$2", "Second!$F$6:$G$7", "Third!$D$4:$E$5"].into_iter().enumerate() {
        let name = format!(r#"<definedName name="_xlnm.Print_Area" localSheetId="{index}">{reference}</definedName>"#);
        assert!(xml.contains(&name), "{name}");
    }

    s.execute("edit.undo", json!({})).unwrap();
    let d = s.doc().unwrap();
    assert_eq!(d.undo.len(), before_undo);
    assert_eq!(d.wb.active_sheet(), 0);
    assert_eq!(d.wb.sheet(0).unwrap().print.print_area, RangeRef::parse("A1:B2"));
    assert_eq!(d.wb.sheet(1).unwrap().print.print_area, None);
    assert_eq!(d.wb.sheet(2).unwrap().print.print_area, RangeRef::parse("D4:E5"));
    assert_eq!(d.wb.sheet(2).unwrap().print.row_breaks, [11]);
    assert_eq!(d.wb.sheet(2).unwrap().print.col_breaks, [6]);
}

#[test]
fn print_area_checks_explicit_targets_before_editing() {
    let mut s = three_print_sheets();
    let second_area = |s: &Session| s.doc().unwrap().wb.sheet(1).unwrap().print.print_area;
    s.execute("pageLayout.printArea", json!({"sheet": "Second", "range": "C3:D4"})).unwrap();
    assert_eq!(second_area(&s), RangeRef::parse("C3:D4"));
    s.execute("pageLayout.printArea", json!({"sheet": 1, "range": "second!E5:F6"})).unwrap();
    assert_eq!(second_area(&s), RangeRef::parse("E5:F6"));

    let d = s.doc().unwrap();
    let (before, undo, redo) = (d.wb.clone(), d.undo.len(), d.redo.len());
    for args in [
        json!({"sheet": "Third", "range": "Second!A1"}),
        json!({"sheet": 0, "range": "Second!A1"}),
        json!({"range": "Missing!A1"}),
        json!({"sheet": 9, "range": "A1"}),
        json!({"sheet": false, "range": "A1"}),
        json!({"sheet": "Second"}),
        json!({"sheet": "Third", "range": "Second!A1", "clear": true}),
    ] {
        assert!(s.execute("pageLayout.printArea", args.clone()).is_err(), "{args}");
        let d = s.doc().unwrap();
        assert!(std::sync::Arc::ptr_eq(&d.wb, &before), "{args}");
        assert_eq!((d.undo.len(), d.redo.len()), (undo, redo), "{args}");
    }

    s.execute("pageLayout.printArea", json!({"sheet": "Second", "clear": true})).unwrap();
    assert_eq!(second_area(&s), None);
    let d = s.doc().unwrap();
    assert_eq!(d.wb.active_sheet(), 0);
    assert_eq!(d.wb.sheet(0).unwrap().print.print_area, RangeRef::parse("A1:B2"));
    assert_eq!(d.wb.sheet(2).unwrap().print.print_area, RangeRef::parse("D4:E5"));
}

fn arabic_face_available() -> bool {
    let mut doc = gridcraft_pdf::PdfDoc::new();
    doc.add_page(100.0, 100.0).text(0.0, 50.0, 10.0, Font::Helvetica, [0, 0, 0], "مرحبا");
    !doc.missing_arabic_font()
}

/// An object-only sheet still starts at A1 so anchors keep their cell, but blank leading pages
/// before a far object must not spend the shared page budget and omit the object.
#[test]
fn an_object_only_sheet_starts_at_the_first_objects_page_band() {
    use gridcraft_core::CellRef;
    use gridcraft_model::{Anchor, Color, Shape, ShapeKind};
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().shapes.push(Shape {
        id: 1,
        kind: ShapeKind::Rectangle,
        anchor: Anchor { cell: CellRef::new(99_999, 0), width: 100.0, height: 60.0, ..Anchor::default() },
        fill: Color::Auto,
        line: Color::Auto,
        text: String::new(),
        format: Default::default(),
        rotation: 0.0,
        math: Default::default(),
    });
    let (lays, truncated) = super::layout::layouts_limited(&wb, &PrintOptions::default());
    assert!(!truncated, "a single far object no longer exhausts the shared page budget");
    assert_eq!(lays.iter().map(|l| l.pages.len()).sum::<usize>(), 1, "one page holds the object");
    let area = lays[0].area;
    assert!(area.start.row > 99_000 && area.end.row >= 99_999, "blank leading pages are skipped: {area:?}");
    // A sheet that fits is not reported as cut.
    let plain = Workbook::new();
    let (_, truncated) = super::layout::layouts_limited(&plain, &PrintOptions::default());
    assert!(!truncated, "an ordinary sheet fits the budget");
}

#[test]
fn flat_text_outline_reach_scales_with_the_print_scale() {
    use gridcraft_model::{Anchor, Color, Shape, ShapeFormat, ShapeKind, ShapeTextAlign};
    let mut wb = Workbook::new();
    {
        let sh = wb.sheet_mut(0).unwrap();
        sh.set_value(CellRef::new(1, 2), gridcraft_core::Value::Number(1.0));
        sh.print.scale = 400;
        sh.shapes.push(Shape {
            id: 1,
            kind: ShapeKind::TextBox,
            anchor: Anchor { cell: CellRef::new(1, 2), dx: 3.0, width: 120.0, height: 40.0, ..Anchor::default() },
            fill: Color::Auto,
            line: Color::Auto,
            text: "A".into(),
            format: ShapeFormat { text_outline: Some((Color::Rgb(0), 20.0)), align: Some(ShapeTextAlign::Left), ..ShapeFormat::default() },
            rotation: 0.0,
            math: Default::default(),
        });
    }
    let r = super::layout::print_range(wb.sheet(0).unwrap()).unwrap();
    assert!(r.start.col < 2, "the 20 pt outline at 400% reaches into the previous column: {r:?}");
}

#[test]
fn zero_by_zero_fit_to_is_disabled_for_measurement_and_pagination() {
    use gridcraft_model::{Anchor, Color, Shape, ShapeFormat, ShapeKind, ShapeTextAlign};
    let build = |fit: Option<(u16, u16)>| {
        let mut wb = Workbook::new();
        {
            let sh = wb.sheet_mut(0).unwrap();
            sh.set_value(CellRef::new(49, 3), gridcraft_core::Value::Number(1.0));
            sh.print.scale = 400;
            sh.print.fit_to = fit;
            sh.shapes.push(Shape {
                id: 1,
                kind: ShapeKind::TextBox,
                anchor: Anchor { cell: CellRef::new(49, 3), dx: 8.0, dy: 8.0, width: 120.0, height: 40.0, ..Anchor::default() },
                fill: Color::Auto,
                line: Color::Auto,
                text: "A".into(),
                format: ShapeFormat { text_outline: Some((Color::Rgb(0), 20.0)), align: Some(ShapeTextAlign::Left), ..ShapeFormat::default() },
                rotation: 0.0,
                math: Default::default(),
            });
        }
        wb
    };
    let plain_wb = build(None);
    let zero_wb = build(Some((0, 0)));
    let plain = super::layout::print_range(plain_wb.sheet(0).unwrap()).unwrap();
    assert_eq!(
        super::layout::print_range(zero_wb.sheet(0).unwrap()),
        Some(plain),
        "a zero-by-zero fit-to setting is disabled for automatic range measurement too"
    );
    let layout_of = |wb: &Workbook| {
        let lay = super::layout::layout_sheet(wb, 0, &PrintOptions::default(), None).unwrap();
        (lay.area, lay.pages.len(), lay.k())
    };
    assert_eq!(layout_of(&zero_wb), layout_of(&plain_wb), "pagination uses the same effective fit as the bounds it measured");
}

#[test]
fn fitted_no_wrap_text_measures_at_the_largest_render_scale() {
    use gridcraft_model::{Anchor, Color, Shape, ShapeFormat, ShapeKind};
    let mut wb = Workbook::new();
    {
        let sh = wb.sheet_mut(0).unwrap();
        sh.set_value(CellRef::new(0, 0), gridcraft_core::Value::Number(1.0));
        sh.print.scale = 50;
        sh.shapes.push(Shape {
            id: 1,
            kind: ShapeKind::TextBox,
            anchor: Anchor { cell: CellRef::new(0, 0), width: 200.0, height: 40.0, ..Anchor::default() },
            fill: Color::Auto,
            line: Color::Auto,
            text: "i".repeat(5_000),
            format: ShapeFormat { no_wrap: true, font_size: Some(4000.0), ..ShapeFormat::default() },
            rotation: 0.0,
            math: Default::default(),
        });
    }
    let fitted = super::layout::print_range_with(wb.sheet(0).unwrap(), true).unwrap();
    let plain = super::layout::print_range_with(wb.sheet(0).unwrap(), false).unwrap();
    assert_eq!(fitted.start, plain.start);
    assert!(fitted.end.row > plain.end.row, "fitted no-wrap measures at scale 1.0's narrower wrap limit: fitted={fitted:?} plain={plain:?}");
}

#[test]
fn a_non_text_shape_camera_does_not_expand_the_print_range() {
    use gridcraft_model::{Anchor, Camera3d, Color, Rotation3d, Scene3d, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let range = |camera: bool| {
        let mut wb = Workbook::new();
        {
            let sh = wb.sheet_mut(0).unwrap();
            sh.set_value(CellRef::new(1, 2), gridcraft_core::Value::Number(1.0));
            sh.shapes.push(Shape {
                id: 1,
                kind: ShapeKind::Rectangle,
                anchor: Anchor { cell: CellRef::new(1, 2), width: 100.0, height: 20.0, ..Anchor::default() },
                fill: Color::Rgb(0x336699),
                line: Color::Auto,
                text: "A".into(),
                format: ShapeFormat {
                    three_d: Some(Shape3d {
                        format: Sp3d::default(),
                        scene: camera.then(|| Scene3d {
                            camera: Camera3d { rotation: Some(Rotation3d { x: 0.0, y: 0.0, z: 90.0 }), ..Camera3d::default() },
                            ..Scene3d::default()
                        }),
                    }),
                    ..ShapeFormat::default()
                },
                rotation: 0.0,
                math: Default::default(),
            });
        }
        super::layout::print_range(wb.sheet(0).unwrap()).unwrap()
    };
    assert_eq!(range(true), range(false), "a plain rectangle ignores its 3-D camera when paginating");
}

#[test]
fn fitted_text_effects_measure_their_size_and_conversion_at_one_scale() {
    use gridcraft_model::{Anchor, Color, Shape, ShapeFormat, ShapeKind};
    let mut wb = Workbook::new();
    {
        let sh = wb.sheet_mut(0).unwrap();
        sh.set_value(CellRef::new(0, 0), gridcraft_core::Value::Number(1.0));
        sh.print.scale = 400;
        sh.shapes.push(Shape {
            id: 1,
            kind: ShapeKind::TextBox,
            anchor: Anchor { cell: CellRef::new(0, 0), width: 100.0, height: 40.0, ..Anchor::default() },
            fill: Color::Auto,
            line: Color::Auto,
            text: "A".into(),
            format: ShapeFormat { font_size: Some(4000.0), no_wrap: true, text_shadow: Some(Color::Rgb(0)), ..ShapeFormat::default() },
            rotation: 0.0,
            math: Default::default(),
        });
    }
    let opts = PrintOptions { fit_to_page: Some(true), ..Default::default() };
    let (lays, truncated) = super::layout::layouts_limited(&wb, &opts);
    assert!(!truncated);
    let pages: usize = lays.iter().map(|l| l.pages.len()).sum();
    assert_eq!(pages, 1, "a fitted shadow must not combine the 400% numerator with the 10% denominator: {pages} pages");
}

#[test]
fn projected_frame_stroke_expands_print_range_and_painted_bounds() {
    use gridcraft_model::{Anchor, Camera3d, Color, Rotation3d, Scene3d, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let mut wb = Workbook::new();
    let shape = Shape {
        id: 1,
        kind: ShapeKind::TextBox,
        anchor: Anchor { cell: CellRef::new(49, 3), dy: 5.0, width: 100.0, height: 20.0, ..Anchor::default() },
        fill: Color::Rgb(0x336699),
        line: Color::Rgb(0x112233),
        text: String::new(),
        format: ShapeFormat {
            line_width_pt: Some(30.0),
            three_d: Some(Shape3d {
                format: Sp3d { extrusion_height: Some(0.0), ..Sp3d::default() },
                scene: Some(Scene3d {
                    camera: Camera3d { rotation: Some(Rotation3d { x: 0.0, y: 0.0, z: 90.0 }), ..Camera3d::default() },
                    ..Scene3d::default()
                }),
            }),
            ..ShapeFormat::default()
        },
        rotation: 0.0,
        math: Default::default(),
    };
    {
        let sh = wb.sheet_mut(0).unwrap();
        sh.set_value(CellRef::new(49, 3), gridcraft_core::Value::Number(1.0));
        sh.shapes.push(shape.clone());
    }
    let r = super::layout::print_range(wb.sheet(0).unwrap()).unwrap();
    assert!(r.start.row <= 46, "the 30 pt projected frame stroke reaches row 46: {r:?}");
    let rect = super::objects::anchor_rect(wb.sheet(0).unwrap(), &shape.anchor);
    let (_, y0, _, _) = super::objects::painted_bounds(&shape, rect, 1.0, 0.75, false);
    assert!(y0 <= 925.0, "painted bounds include the projected frame stroke: y0={y0}");
}

#[test]
fn painted_bounds_measure_no_wrap_text_on_ordinary_shapes() {
    use gridcraft_model::{Anchor, Color, Shape, ShapeFormat, ShapeKind};
    let shape = Shape {
        id: 1,
        kind: ShapeKind::Rectangle,
        anchor: Anchor::default(),
        fill: Color::Rgb(0x336699),
        line: Color::Auto,
        text: "i".repeat(100),
        format: ShapeFormat { font: Some("Courier".into()), font_size: Some(11.0), no_wrap: true, ..ShapeFormat::default() },
        rotation: 0.0,
        math: Default::default(),
    };
    let (_, _, width, _) = super::objects::painted_bounds(&shape, (100.0, 100.0, 40.0, 20.0), 1.0, 0.75, false);
    assert!(width > 500.0, "a no-wrap Rectangle label paints past its 40 px anchor and must be measured: width={width}");
}

#[test]
fn painted_bounds_cover_the_maximum_bevel_fringe_reach() {
    use gridcraft_model::{Anchor, Bevel3d, BevelPreset, Color, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let shape = Shape {
        id: 1,
        kind: ShapeKind::WordArt,
        anchor: Anchor::default(),
        fill: Color::Rgb(0x336699),
        line: Color::Auto,
        text: "A".into(),
        format: ShapeFormat {
            three_d: Some(Shape3d {
                format: Sp3d {
                    bevel_top: Some(Bevel3d { width: 4.0, height: 4.0, preset: BevelPreset::Circle }),
                    extrusion_height: Some(0.0),
                    ..Default::default()
                },
                scene: None,
            }),
            ..ShapeFormat::default()
        },
        rotation: 0.0,
        math: Default::default(),
    };
    let (_, y0, _, _) = super::objects::painted_bounds(&shape, (100.0, 100.0, 400.0, 200.0), 1.0, 1.0, false);
    assert!((93.0..=93.75).contains(&y0), "the 4 pt bevel fringe can reach 4*sqrt(1+1.2^2) ~ 6.25 sheet pixels: y0={y0}");
}

#[test]
fn painted_bounds_are_cached_across_pages() {
    use gridcraft_model::{Anchor, Color, Shape, ShapeFormat, ShapeKind};
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().shapes.push(Shape {
            id: 1,
            kind: ShapeKind::TextBox,
            anchor: Anchor { cell: CellRef::new(1, 1), width: 80.0, height: 30.0, ..Anchor::default() },
            fill: Color::Auto,
            line: Color::Auto,
            text: "cached label".into(),
            format: ShapeFormat::default(),
            rotation: 0.0,
            math: Default::default(),
        });
    }
    s.execute("pageLayout.pageSetup", json!({"printArea": "A1:B400", "rowBreaks": [100, 200, 300]})).unwrap();
    super::objects::reset_painted_bounds_calls();
    let r = s.execute("file.exportPdf", json!({})).unwrap();
    assert!(r["pages"].as_u64().unwrap() >= 4, "{r}");
    assert_eq!(super::objects::painted_bounds_calls(), 1, "one shape is measured once per layout, not once per page");
}

#[test]
fn header_footer_room_counts_each_line_slack() {
    let room = super::hf_text_room("a\nb\nc");
    assert_eq!(room, super::objects::text_room("a") + super::objects::text_room("b") + super::objects::text_room("c"));
    assert!(super::hf_text_room("a\nb") > super::objects::text_room("a\nb"), "each line pays its own wrapper slack");
    assert_eq!(super::hf_text_room(""), 0);
}

#[test]
fn a_fitted_object_only_sheet_keeps_a_far_object_within_budget() {
    use gridcraft_model::{Anchor, Color, Shape, ShapeKind};
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().shapes.push(Shape {
        id: 1,
        kind: ShapeKind::Rectangle,
        anchor: Anchor { cell: CellRef::new(99_999, 0), width: 100.0, height: 60.0, ..Anchor::default() },
        fill: Color::Auto,
        line: Color::Auto,
        text: String::new(),
        format: Default::default(),
        rotation: 0.0,
        math: Default::default(),
    });
    let opts = PrintOptions { fit_to_page: Some(true), ..Default::default() };
    let (lays, truncated) = super::layout::layouts_limited(&wb, &opts);
    assert!(!truncated, "fit-to-page trims leading blank pages before fitting");
    let pages: usize = lays.iter().map(|l| l.pages.len()).sum();
    assert!(pages <= 4, "the fitted sheet stays small: {pages}");
    let area = lays[0].area;
    assert!(area.start.row > 99_000 && area.end.row >= 99_999, "the far object is kept: {area:?}");
}

#[test]
fn object_only_trim_keeps_painted_content_above_the_first_anchor() {
    use gridcraft_model::{Anchor, Camera3d, Color, Rotation3d, Scene3d, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let mut wb = Workbook::new();
    {
        let sh = wb.sheet_mut(0).unwrap();
        sh.print.row_breaks = vec![100];
        sh.shapes.push(Shape {
            id: 1,
            kind: ShapeKind::TextBox,
            anchor: Anchor { cell: CellRef::new(100, 3), width: 1000.0, height: 20.0, ..Anchor::default() },
            fill: Color::Rgb(0x336699),
            line: Color::Auto,
            text: "A".into(),
            format: ShapeFormat {
                three_d: Some(Shape3d {
                    format: Sp3d { extrusion_height: Some(0.0), ..Sp3d::default() },
                    scene: Some(Scene3d {
                        camera: Camera3d { rotation: Some(Rotation3d { x: 0.0, y: 0.0, z: 90.0 }), ..Camera3d::default() },
                        ..Scene3d::default()
                    }),
                }),
                ..ShapeFormat::default()
            },
            rotation: 0.0,
            math: Default::default(),
        });
    }
    let layout = super::layout::layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
    assert!(layout.area.start.row < 100, "the projected card extends above the anchor's band: {:?}", layout.area);
    assert!(layout.area.end.row >= 100);
}

#[test]
fn equation_latex_source_does_not_expand_the_print_range() {
    use gridcraft_model::{Anchor, Color, Shape, ShapeFormat, ShapeKind};
    let range = |text: String| {
        let mut wb = Workbook::new();
        {
            let sh = wb.sheet_mut(0).unwrap();
            sh.set_value(CellRef::new(1, 2), gridcraft_core::Value::Number(1.0));
            sh.shapes.push(Shape {
                id: 1,
                kind: ShapeKind::Equation,
                anchor: Anchor { cell: CellRef::new(1, 2), width: 40.0, height: 40.0, ..Anchor::default() },
                fill: Color::Auto,
                line: Color::Auto,
                text,
                format: ShapeFormat::default(),
                rotation: 0.0,
                math: Default::default(),
            });
        }
        super::layout::print_range(wb.sheet(0).unwrap()).unwrap()
    };
    let short = range("x".into());
    let long = range(format!("x{}", "\n".repeat(200)));
    assert_eq!(short, long, "the equation's LaTeX source is not measured as wrapped text");
}

#[test]
fn removed_3d_wordart_outline_does_not_expand_the_print_range() {
    use gridcraft_model::{Anchor, Color, Shape, Shape3d, ShapeFormat, ShapeKind, ShapeTextAlign, Sp3d};
    let range = |removed: bool| {
        let mut wb = Workbook::new();
        {
            let sh = wb.sheet_mut(0).unwrap();
            sh.set_value(CellRef::new(1, 2), gridcraft_core::Value::Number(1.0));
            sh.shapes.push(Shape {
                id: 1,
                kind: ShapeKind::WordArt,
                anchor: Anchor { cell: CellRef::new(1, 2), width: 40.0, height: 20.0, ..Anchor::default() },
                fill: Color::Rgb(0x336699),
                line: Color::Auto,
                text: "A".into(),
                format: ShapeFormat {
                    align: Some(ShapeTextAlign::Left),
                    outline_removed: removed,
                    three_d: Some(Shape3d { format: Sp3d { extrusion_height: Some(0.0), ..Sp3d::default() }, scene: None }),
                    ..ShapeFormat::default()
                },
                rotation: 0.0,
                math: Default::default(),
            });
        }
        super::layout::print_range_with(wb.sheet(0).unwrap(), true).unwrap()
    };
    let drawn = range(false);
    let removed = range(true);
    assert!(
        drawn != removed
            && drawn.start.row <= removed.start.row
            && drawn.start.col <= removed.start.col
            && drawn.end.row >= removed.end.row
            && drawn.end.col >= removed.end.col,
        "the generated outline expanded the fitted page while removal kept the tighter bounds: drawn={drawn:?} removed={removed:?}"
    );
}

#[test]
fn a_projected_card_clip_is_installed_outside_the_body_clip() {
    use gridcraft_model::{Anchor, Camera3d, Color, Rotation3d, Scene3d, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let mut s = s();
    s.execute("pageLayout.pageSetup", json!({"printArea": "D2:E3"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().shapes.push(Shape {
            id: 1,
            kind: ShapeKind::TextBox,
            anchor: Anchor { cell: CellRef::new(1, 3), width: 100.0, height: 40.0, ..Anchor::default() },
            fill: Color::Rgb(0x336699),
            line: Color::Auto,
            text: "A".into(),
            format: ShapeFormat {
                three_d: Some(Shape3d {
                    format: Sp3d { extrusion_height: Some(0.0), ..Sp3d::default() },
                    scene: Some(Scene3d {
                        camera: Camera3d { rotation: Some(Rotation3d { x: 0.0, y: 0.0, z: 60.0 }), ..Camera3d::default() },
                        ..Scene3d::default()
                    }),
                }),
                ..ShapeFormat::default()
            },
            rotation: 0.0,
            math: Default::default(),
        });
    }
    let page = pdf_pages(&mut s).remove(0);
    let line_start = |at: usize| page[..at].rfind('\n').map_or(0, |i| i + 1);
    let clip_lines: Vec<(usize, &str)> =
        page.match_indices(" re W n").map(|(at, _)| (line_start(at), page[line_start(at)..at + " re W n".len()].trim_end())).collect();
    let (band_at, _) = clip_lines.iter().find(|(_, l)| l.starts_with("0 ")).copied().expect("the card clip spans the page width");
    let (body_at, _) =
        clip_lines.iter().rev().find(|&&(at, l)| at < band_at && !l.starts_with("0 ")).copied().expect("a body clip precedes the page-wide clip");
    assert!(page[body_at..band_at].lines().any(|l| l == "Q"), "the body clip is restored before the card's page-wide clip:\n{page}");
}

#[test]
fn full_turn_camera_rotations_print_like_an_unturned_card() {
    use gridcraft_model::{Anchor, Camera3d, Color, Rotation3d, Scene3d, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let page = |z: f32| {
        let mut s = s();
        s.execute("pageLayout.pageSetup", json!({"printArea": "D2:E3"})).unwrap();
        {
            let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
            wb.sheet_mut(0).unwrap().shapes.push(Shape {
                id: 1,
                kind: ShapeKind::TextBox,
                anchor: Anchor { cell: CellRef::new(1, 3), width: 100.0, height: 40.0, ..Anchor::default() },
                fill: Color::Rgb(0x336699),
                line: Color::Auto,
                text: "A".into(),
                format: ShapeFormat {
                    three_d: Some(Shape3d {
                        format: Sp3d { extrusion_height: Some(0.0), ..Sp3d::default() },
                        scene: Some(Scene3d {
                            camera: Camera3d { rotation: Some(Rotation3d { x: 0.0, y: 0.0, z }), ..Camera3d::default() },
                            ..Scene3d::default()
                        }),
                    }),
                    ..ShapeFormat::default()
                },
                rotation: 0.0,
                math: Default::default(),
            });
        }
        pdf_pages(&mut s).remove(0)
    };
    let upright = page(0.0);
    assert!(upright.contains("(A) Tj"), "the unturned card prints its label: {upright}");
    assert!(!upright.lines().any(|l| l.starts_with("0 ") && l.ends_with(" re W n")), "an unturned card keeps the body clip: {upright}");
    for turn in [360.0, -360.0] {
        assert_eq!(page(turn), upright, "a {turn} degree camera rotation leaves the card and clip unturned");
    }
}

#[test]
fn editing_page_boundaries_follow_paper_and_orientation_without_changing_print_range() {
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().print.paper = "A4".into();
    let overlay = |wb: &Workbook| {
        let layout = layout_sheet(wb, 0, &PrintOptions::default(), None).unwrap();
        let original = (layout.area, layout.row_bands.clone(), layout.col_bands.clone(), layout.pages.clone());
        let (rows, cols) = page_break_bands(wb.sheet(0).unwrap(), &layout);
        assert_eq!((layout.area, layout.row_bands.clone(), layout.col_bands.clone(), layout.pages.clone()), original);
        assert_eq!(layout.row_bands.len(), 1);
        assert_eq!(layout.col_bands.len(), 1);
        (rows[0].1, cols[0].1)
    };
    let portrait = overlay(&wb);
    assert!(portrait.0 > 0 && portrait.1 > 0, "an empty one-page sheet still shows its capacity");
    wb.sheet_mut(0).unwrap().print.orientation = Orientation::Landscape;
    let landscape = overlay(&wb);
    assert!(landscape.1 > portrait.1 && landscape.0 < portrait.0);
    wb.sheet_mut(0).unwrap().print.paper = "A3".into();
    let larger = overlay(&wb);
    assert!(larger.0 > landscape.0 && larger.1 > landscape.1);
}

#[test]
fn right_to_left_sheets_mirror_link_rectangles_and_targets() {
    fn numbers_after(pdf: &[u8], key: &str, n: usize) -> Vec<f32> {
        let text = String::from_utf8_lossy(pdf);
        let at = text.find(key).unwrap() + key.len();
        text[at..].split([' ', ']']).filter_map(|t| t.parse().ok()).take(n).collect()
    }
    let mut s = s();
    s.execute("insert.link", json!({"cell": "A1", "target": "https://example.org/report"})).unwrap();
    s.execute("insert.link", json!({"cell": "A2", "target": "Sheet1!B60"})).unwrap();
    s.execute("cell.set", json!({"cell": "B60", "input": "Destination"})).unwrap();
    let (ltr, _) = pdf_of(&mut s, json!({}));
    s.execute("view.rightToLeft", json!({"on": true})).unwrap();
    let (rtl, _) = pdf_of(&mut s, json!({}));
    let axis = numbers_after(&ltr, "/MediaBox [", 4)[2];
    let (l, r) = (numbers_after(&ltr, "/Rect [", 4), numbers_after(&rtl, "/Rect [", 4));
    assert!((r[0] - (axis - l[2])).abs() < 0.01 && (r[2] - (axis - l[0])).abs() < 0.01, "{l:?} mirrors to {r:?}");
    assert_eq!(r[1], l[1]);
    let b_width = s.doc().unwrap().wb.active().unwrap().col_width(1);
    let (lx, rx) = (numbers_after(&ltr, "/XYZ ", 1)[0], numbers_after(&rtl, "/XYZ ", 1)[0]);
    let k = (l[2] - l[0]) / s.doc().unwrap().wb.active().unwrap().col_width(0);
    assert!((rx - (axis - lx - b_width * k)).abs() < 0.01, "target {lx} mirrors to {rx}");
}

#[test]
fn dense_waterfall_pdf_paints_each_increase_and_decrease_in_order() {
    let mut s = s();
    let mut rows = vec![json!(["Step", "Change"])];
    rows.extend((0..400).map(|i| json!([format!("S{i}"), if i % 2 == 0 { -1 } else { 1 }])));
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:B401", "at": "D2", "type": "waterfall", "width": 180})).unwrap();
    s.execute("chart.set", json!({"legend": "none"})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({"fitToPage": true}));
    // Each change switches fill colour. Check the paint operators in the PDF, after layout.
    let text = String::from_utf8_lossy(&pdf);
    let mut change = None;
    let mut bars = Vec::new();
    for line in text.lines() {
        match line {
            "0.839 0.31 0.271 rg" => change = Some(-1),
            "0.243 0.608 0.373 rg" => change = Some(1),
            _ if line.ends_with(" rg") => change = None,
            _ if line.ends_with(" re f") => bars.extend(change),
            _ => {}
        }
    }
    assert_eq!(bars, [-1, 1].repeat(200));
}

#[test]
fn chart_data_table_prints_formatted_values_and_follows_recalculation() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "Sales"], ["Q1", 1234], ["Q2", 5678]]})).unwrap();
    s.execute("home.numberFormat", json!({"range": "B2:B3", "format": "#,##0.00"})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:B3", "at": "D2", "type": "column"})).unwrap();
    let (off, pages) = pdf_of(&mut s, json!({"fitToPage": true}));
    assert_eq!(pages, 1);
    let count = |bytes: &[u8], text: &str| String::from_utf8_lossy(bytes).matches(text).count();
    s.execute("chart.set", json!({"dataTable": true})).unwrap();
    let (on, _) = pdf_of(&mut s, json!({"fitToPage": true}));
    assert_eq!(count(&on, "(1,234.00) Tj"), count(&off, "(1,234.00) Tj") + 1);
    assert_eq!(count(&on, "(5,678.00) Tj"), count(&off, "(5,678.00) Tj") + 1);
    s.execute("cell.set", json!({"cell": "B2", "input": "=1000+111"})).unwrap();
    let (updated, _) = pdf_of(&mut s, json!({"fitToPage": true}));
    assert!(!contains(&updated, "(1,234.00) Tj"));
    assert!(count(&updated, "(1,111.00) Tj") >= 2, "cell and chart data table both print the new value");
}

#[test]
fn print_range_covers_text_overflowing_the_last_column() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "AAAAAAAAAAAAAAAAAAAA"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["range"], "A1:D1");
    // Text from an earlier column that runs past the last used one counts too.
    s.execute("cell.set", json!({"cell": "B2", "input": "x"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["range"], "A1:D2");
    // A print area set by the user is kept as it is.
    s.execute("pageLayout.pageSetup", json!({"printArea": "A1:B2"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["range"], "A1:B2");
}

#[test]
fn print_range_ignores_overflowing_text_in_hidden_rows_and_columns() {
    let long = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let mut rows = s();
    rows.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    rows.execute("cell.set", json!({"cell": "A2", "input": long})).unwrap();
    rows.execute("home.hideRows", json!({"rows": "2:2"})).unwrap();
    let pv = rows.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["range"], "A1:A2");
    rows.execute("home.unhideRows", json!({"rows": "2:2"})).unwrap();
    let pv = rows.execute("file.printPreview", json!({})).unwrap();
    assert_ne!(pv["pageList"][0]["range"], "A1:A2", "visible long text still widens the range");

    let mut cols = s();
    cols.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    cols.execute("cell.set", json!({"cell": "C1", "input": long})).unwrap();
    cols.execute("home.hideColumns", json!({"cols": "C:C"})).unwrap();
    let pv = cols.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["range"], "A1:C1");
}

#[test]
fn pdf_export_keeps_safe_links_on_their_printed_pages() {
    let mut s = s();
    s.execute("insert.link", json!({"cell": "A1", "target": "https://example.org/report"})).unwrap();
    s.execute("insert.link", json!({"cell": "A2", "target": "Sheet1!A60"})).unwrap();
    s.execute("insert.link", json!({"cell": "A3", "target": "file:///private/report"})).unwrap();
    s.execute("cell.set", json!({"cell": "A60", "input": "Destination"})).unwrap();
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 2);
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Subtype /Link").count(), 2);
    assert!(text.contains("/URI (https://example.org/report)"));
    assert!(text.contains("/Dest [") && text.contains("/XYZ "));
    assert!(!text.contains("/URI (file:"));

    // A link to a cell omitted by the selected print range must not point to a nonexistent
    // destination. The external link in the selected range remains clickable.
    let (cropped, _) = pdf_of(&mut s, json!({"range": "A1:A3"}));
    let cropped = String::from_utf8_lossy(&cropped);
    assert_eq!(cropped.matches("/Subtype /Link").count(), 1);
    assert!(!cropped.contains("/Dest ["));
}

#[test]
fn pdf_export_rotates_a_shape_outline_and_its_text() {
    let make_page = |rotation| {
        let mut s = s();
        let id = s
            .execute(
                "insert.shape",
                json!({"kind": "rectangle", "at": "A1", "width": 120, "height": 60, "text": "TURNED", "fill": "#FF0000", "line": "#0000FF"}),
            )
            .unwrap()["shape"]
            .as_u64()
            .unwrap();
        if rotation != 0 {
            s.execute("object.move", json!({"kind": "shape", "id": id, "at": "A1", "rotation": rotation})).unwrap();
        }
        pdf_pages(&mut s).remove(0)
    };
    let upright = make_page(0);
    let turned = make_page(90);
    let red_path = |page: &str| {
        let start = page.find("1 0 0 rg").expect("red rectangle fill");
        let tail = &page[start..];
        let end = tail.find(" B").expect("filled and stroked rectangle path") + 2;
        tail[..end].to_string()
    };
    assert_ne!(red_path(&upright), red_path(&turned), "the rectangle's printed outline is rotated");
    assert!(turned.contains("0 -1 1 0") && turned.contains("(TURNED) Tj"), "shape text uses the rotation matrix: {turned}");
}
#[test]
fn pdf_export_omits_no_outline_line_and_arrow_paths() {
    for kind in ["line", "arrow"] {
        let mut s = s();
        s.execute("cell.set", json!({"cell": "A1", "input": "Page contents"})).unwrap();
        s.execute("pageLayout.pageSetup", json!({"printArea": "A1:D4"})).unwrap();
        let blank = pdf_pages(&mut s).remove(0);
        let paths = |page: &str| (page.matches(" l S").count(), page.matches(" h f").count());
        let (strokes, fills) = paths(&blank);

        s.execute("insert.shape", json!({"kind": kind, "at": "B2", "width": 72, "height": 24, "line": "#0000FF", "fill": "#0000FF"})).unwrap();
        let mut page_for = |no_line, width| {
            let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
            let format = &mut wb.sheet_mut(0).unwrap().shapes[0].format;
            format.no_line = no_line;
            format.line_width_pt = width;
            pdf_pages(&mut s).remove(0)
        };
        let legacy = page_for(false, None);
        let authored = page_for(false, Some(4.0));
        for visible in [&legacy, &authored] {
            assert_eq!(paths(visible), (strokes + 1, fills + usize::from(kind == "arrow")), "{kind} segment and arrowhead");
        }
        let stroke_width = |page: &str| {
            let (_, path) = page.split_once("0 0 1 RG\n").expect("blue segment stroke");
            path.lines().find_map(|line| line.strip_suffix(" w")).unwrap().parse::<f32>().unwrap()
        };
        assert!(stroke_width(&authored) > stroke_width(&legacy), "{kind} uses its authored width");
        for width in [None, Some(4.0)] {
            let hidden = page_for(true, width);
            assert_eq!(paths(&hidden), (strokes, fills), "{kind} no-outline suppresses both segment and arrowhead");
        }
    }
}

#[test]
fn arabic_with_characters_its_font_lacks_still_exports() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "مرحبا 😀"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "مرحبا Привет"})).unwrap();
    let out = s.execute("file.exportPdf", json!({})).unwrap();
    assert_eq!(out["pages"], 1);
}

#[test]
fn wrap_text_keeps_dates_on_one_line_in_pdf() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1:B1", "values": [[46363, 46363]]})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A1:B1", "code": "mm/dd/yyyy"})).unwrap();
    s.execute("home.wrapText", json!({"range": "A1:B1", "on": true})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "A:A", "width": 30})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "B:B", "width": 120})).unwrap();
    let page = pdf_pages(&mut s).remove(0);
    assert!(page.contains("(##"), "the narrow date is printed as hashes: {page}");
    assert_eq!(page.matches("(12/07/2026) Tj").count(), 1, "only the wide date is printed in full");
}

#[test]
fn rotated_wrapped_dates_fit_the_row_height_in_pdf() {
    for (angle, matrix) in [("up", "\n0 1 -1 0 "), ("down", "\n0 -1 1 0 ")] {
        let mut s = s();
        s.execute("range.setValues", json!({"range": "A1", "values": [[46363]]})).unwrap();
        s.execute("home.numberFormat", json!({"range": "A1", "code": "mm/dd/yyyy"})).unwrap();
        s.execute("home.wrapText", json!({"range": "A1", "on": true})).unwrap();
        s.execute("home.orientation", json!({"range": "A1", "angle": angle})).unwrap();
        s.execute("home.columnWidth", json!({"cols": "A:A", "width": 30})).unwrap();
        s.execute("home.rowHeight", json!({"rows": "1:1", "height": 267})).unwrap();
        let tall = pdf_pages(&mut s).remove(0);
        assert!(tall.contains(matrix), "the date is rotated {angle}: {tall}");
        assert_eq!(tall.matches("(12/07/2026) Tj").count(), 1, "the tall cell fits the whole date: {tall}");

        s.execute("home.columnWidth", json!({"cols": "A:A", "width": 120})).unwrap();
        s.execute("home.rowHeight", json!({"rows": "1:1", "height": 30})).unwrap();
        let short = pdf_pages(&mut s).remove(0);
        assert!(short.contains(matrix) && short.contains("(##"), "the short cell prints rotated hashes: {short}");
        assert!(!short.contains("(12/07/2026) Tj"), "column width cannot make the rotated date fit: {short}");
    }
}

#[test]
fn rotated_wrapped_general_uses_row_height_and_region_in_pdf() {
    for (angle, matrix) in [("up", "\n0 1 -1 0 "), ("down", "\n0 -1 1 0 ")] {
        let mut s = s();
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).region = gridcraft_core::region::find("de-DE").unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": 1234.5})).unwrap();
        s.execute("home.wrapText", json!({"range": "A1", "on": true})).unwrap();
        s.execute("home.orientation", json!({"range": "A1", "angle": angle})).unwrap();
        s.execute("home.columnWidth", json!({"cols": "A:A", "width": 20})).unwrap();
        s.execute("home.rowHeight", json!({"rows": "1:1", "height": 267})).unwrap();
        let tall = pdf_pages(&mut s).remove(0);
        assert!(tall.contains(matrix) && tall.contains("(1234,5) Tj"), "{angle}: the tall cell fits the full regional number: {tall}");

        s.execute("home.columnWidth", json!({"cols": "A:A", "width": 120})).unwrap();
        s.execute("home.rowHeight", json!({"rows": "1:1", "height": 20})).unwrap();
        let short = pdf_pages(&mut s).remove(0);
        assert!(short.contains(matrix) && !short.contains("(1234,5) Tj"), "{angle}: a wider column cannot compensate for a short row: {short}");
    }
}

#[test]
fn unwrapped_upright_dates_keep_their_pdf_shrink_to_fit() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[46363]]})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A1", "code": "mm/dd/yyyy"})).unwrap();
    s.execute("home.fontSize", json!({"range": "A1", "size": 24})).unwrap();
    s.execute("home.shrinkToFit", json!({"range": "A1", "on": true})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "1:1", "height": 267})).unwrap();
    for angle in ["up", "down"] {
        s.execute("home.orientation", json!({"range": "A1", "angle": angle})).unwrap();
        s.execute("home.columnWidth", json!({"cols": "A:A", "width": 20})).unwrap();
        let (narrow, _) = pdf_of(&mut s, json!({}));
        let size = text_at(&narrow, "12/07/2026").expect("Shrink to Fit prints the full date").1;
        assert!(size < 24.0, "{angle}: the narrow column shrinks the date even with a tall row");
        s.execute("home.columnWidth", json!({"cols": "A:A", "width": 300})).unwrap();
        let (wide, _) = pdf_of(&mut s, json!({}));
        assert_eq!(text_at(&wide, "12/07/2026").map(|(_, size)| size), Some(24.0), "{angle}: the wide column fits the date");
    }
}

#[test]
fn wrapping_keeps_combining_marks_with_their_letters() {
    let word = "a\u{301}a\u{301}a\u{301}a\u{301}";
    let lines = wrap_lines(word, Font::Helvetica, 10.0, 7.0, TextDirection::Auto);
    assert_eq!(lines.iter().map(|line| line.text.as_str()).collect::<String>(), word);
    assert!(lines.iter().all(|line| line.text == "a\u{301}"));
}

#[test]
fn arabic_cells_headers_and_charts_export_searchable_shaped_text() {
    if !arabic_face_available() && std::env::var_os("CRAFT_FONTS_REQUIRED").is_none() {
        return;
    }
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["مَرْحَبًا 123 (ABC)", "القيمة"], ["تفاح", 3], ["كمثرى", 5], ["العَرَبِيَّة العَرَبِيَّة العَرَبِيَّة العَرَبِيَّة العَرَبِيَّة", null], ["تقرير ١٢٣ (ABC)", null], ["مرحبا", null]]})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "A:B", "chars": 32})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "1:6", "height": 50})).unwrap();
    s.execute("home.fontSize", json!({"range": "A1:B6", "size": 20})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "4:4", "height": 90})).unwrap();
    s.execute("home.bold", json!({"range": "A2"})).unwrap();
    s.execute("home.italic", json!({"range": "A3"})).unwrap();
    s.execute("home.wrapText", json!({"range": "A4"})).unwrap();
    s.execute("home.orientation", json!({"range": "A6", "angle": 30})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"header": "&Cتقرير المبيعات 2026", "gridlines": true})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
    {
        let d = s.doc_mut().unwrap();
        let wb = std::sync::Arc::make_mut(&mut d.wb);
        for chart in &mut wb.sheet_mut(0).unwrap().charts {
            chart.anchor.cell = CellRef::new(8, 0);
            chart.anchor.width = 500.0;
            chart.anchor.height = 280.0;
        }
    }
    let (pdf, pages) = pdf_of(&mut s, json!({"fitToPage": true}));
    assert_eq!(pages, 1);
    assert!(contains(&pdf, "/Subtype /Type3"));
    for text in ["مَرْحَبًا 123 (ABC)", "تقرير المبيعات 2026", "القيمة", "تفاح", "كمثرى"] {
        let utf16 = text.encode_utf16().map(|unit| format!("{unit:04X}")).collect::<String>();
        assert!(contains(&pdf, &format!("/ActualText <FEFF{utf16}>")), "missing text {text}");
    }
    let lines = wrap_lines("العَرَبِيَّةالعَرَبِيَّة", Font::Helvetica, 20.0, 40.0, TextDirection::Auto);
    assert_eq!(lines.iter().map(|line| line.text.as_str()).collect::<String>(), "العَرَبِيَّةالعَرَبِيَّة");
    assert!(lines.iter().all(|line| !line.text.starts_with(['َ', 'ِ', 'ُ', 'ّ', 'ْ'])));
    assert!(lines.iter().all(|line| gridcraft_pdf::text_width_with_direction(Font::Helvetica, 20.0, &line.text, line.direction) <= 40.0));
    let path = std::env::temp_dir().join(format!("gridcraft-arabic-export-{}.pdf", std::process::id()));
    std::fs::write(&path, &pdf).unwrap();
    eprintln!("Arabic PDF artifact: {}", path.display());
}

#[test]
fn arabic_reading_order_export_artifact() {
    if !arabic_face_available() && std::env::var_os("CRAFT_FONTS_REQUIRED").is_none() {
        return;
    }
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Context", "LeftToRight", "RightToLeft"], ["مرحبا ABC !", "مرحبا ABC !", "مرحبا ABC !"], ["123 مرحبا ABC", "123 مرحبا ABC", "123 مرحبا ABC"], ["(مرحبا) ABC", "(مرحبا) ABC", "(مرحبا) ABC"], ["مرحبا ABC ! DEF ? مرحبا", "مرحبا ABC ! DEF ? مرحبا", "مرحبا ABC ! DEF ? مرحبا"]]})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "A:C", "chars": 24})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "1:5", "height": 60})).unwrap();
    s.execute("home.fontSize", json!({"range": "A2:C5", "size": 18})).unwrap();
    for (range, order) in [("A2:A5", "Context"), ("B2:B5", "LeftToRight"), ("C2:C5", "RightToLeft")] {
        s.execute("home.formatCells", json!({"range": range, "style": {"align": {"reading_order": order}}})).unwrap();
    }
    s.execute("home.wrapText", json!({"range": "A5:C5"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"gridlines": true, "header": "&CArabic cell reading order"})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    for text in ["مرحبا ABC !", "123 مرحبا ABC", "(مرحبا) ABC"] {
        let utf16 = text.encode_utf16().map(|unit| format!("{unit:04X}")).collect::<String>();
        assert!(contains(&pdf, &format!("/ActualText <FEFF{utf16}>")));
    }
    let path = std::env::temp_dir().join(format!("gridcraft-arabic-reading-order-{}.pdf", std::process::id()));
    std::fs::write(&path, &pdf).unwrap();
    eprintln!("Arabic reading-order PDF artifact: {}", path.display());
}

#[test]
fn wrapped_lines_keep_the_paragraph_direction() {
    let lines = wrap_lines("مرحبا ABC ! DEF ?\nLatin مرحبا !", Font::Helvetica, 10.0, 30.0, TextDirection::Auto);
    let split = lines.iter().position(|l| l.text.starts_with("Latin")).unwrap();
    assert!(split > 0);
    assert!(lines[..split].iter().all(|l| l.direction == TextDirection::RightToLeft));
    assert!(lines[split..].iter().all(|l| l.direction == TextDirection::LeftToRight));
    let lines = wrap_lines("123 مرحبا ABC !", Font::Helvetica, 10.0, 30.0, TextDirection::Context.resolve("123 مرحبا ABC !"));
    assert!(lines.iter().all(|l| l.direction == TextDirection::LeftToRight));
}

fn exported_text_x(pdf: &[u8], text: &str) -> f32 {
    let pdf = String::from_utf8_lossy(pdf);
    let marker = format!("({text}) Tj");
    let before = &pdf[..pdf.find(&marker).unwrap()];
    let matrix = before.lines().rev().find(|line| line.ends_with(" Tm")).unwrap();
    matrix.split_whitespace().nth(4).unwrap().parse().unwrap()
}

#[test]
fn cell_reading_order_and_conditional_context_reach_pdf() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "ABC !"})).unwrap();
    s.execute("home.formatCells", json!({"range": "A1", "style": {"align": {"reading_order": "RightToLeft"}}})).unwrap();
    let (rtl, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&rtl, "(! ABC) Tj"));
    assert!(!contains(&rtl, "/Subtype /Type3"));
    s.execute("home.conditionalFormat", json!({"range": "A1", "rule": {"type": "noBlanks", "style": {"align": {"reading_order": "Context"}}}}))
        .unwrap();
    let (context, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&context, "(ABC !) Tj"));
    assert!(!contains(&context, "(! ABC) Tj"));
    assert!(exported_text_x(&rtl, "! ABC") > exported_text_x(&context, "ABC !"));
}

#[test]
fn rtl_sheet_sparkline_reflects_with_cell_geometry() {
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    sh.set_value(CellRef::new(0, 0), Value::Number(1.0));
    sh.set_value(CellRef::new(1, 0), Value::Number(3.0));
    sh.sparklines.push(Sparkline {
        cell: CellRef::new(0, 1),
        source: "A1:A2".into(),
        kind: SparklineKind::Line,
        color: Color::rgb(255, 0, 0),
        markers: false,
        group: None,
    });
    let options = PrintOptions { ranges: RangeRef::parse("A1:B2").into_iter().collect(), ..PrintOptions::default() };
    let ltr = render_pdf(&wb, &layouts(&wb, &options), "", "").unwrap().bytes;
    wb.sheet_mut(0).unwrap().right_to_left = true;
    let rtl = render_pdf(&wb, &layouts(&wb, &options), "", "").unwrap().bytes;
    let points = |pdf: &[u8]| {
        let pdf = String::from_utf8_lossy(pdf);
        let after = pdf.split("1 0 0 RG\n").nth(1).unwrap();
        let line = after.lines().find(|line| line.ends_with(" l  S")).unwrap();
        let values: Vec<_> = line.split_whitespace().collect();
        (values[0].parse::<f32>().unwrap(), values[3].parse::<f32>().unwrap())
    };
    let (left0, left1) = points(&ltr);
    let (right0, right1) = points(&rtl);
    assert!(left0 < left1 && right0 > right1);
    assert!((left0 + right0 - 612.0).abs() < 0.001);
    assert!((left1 + right1 - 612.0).abs() < 0.001);
}

#[test]
fn pdf_keeps_dense_sparkline_bars_separate() {
    const BARS: u32 = 512;
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    for row in 0..BARS {
        sh.set_value(CellRef::new(row, 0), Value::Number(f64::from(1 + row % 2)));
    }
    sh.sparklines.push(Sparkline {
        cell: CellRef::new(0, 1),
        source: format!("A1:A{BARS}"),
        kind: SparklineKind::Column,
        color: Color::rgb(255, 0, 255),
        markers: false,
        group: None,
    });

    let options = PrintOptions { ranges: RangeRef::parse("B1").into_iter().collect(), ..PrintOptions::default() };
    let pdf = render_pdf(&wb, &layouts(&wb, &options), "", "").unwrap().bytes;

    let commands = String::from_utf8_lossy(&pdf);
    let (_, sparkline) = commands.split_once("1 0 1 rg\n").unwrap();
    let rectangles: Vec<_> = sparkline.lines().take_while(|line| line.ends_with(" re f")).collect();
    assert_eq!(rectangles.len(), BARS as usize, "one vector rectangle per bar");
    let height = |rect: &str| rect.split_whitespace().nth(3).unwrap().parse::<f32>().unwrap();
    assert!(height(rectangles[0]) < height(rectangles[1]), "the first short bar stays shorter than its neighbor");
}

#[test]
fn explicit_left_and_right_keep_their_side_on_a_right_to_left_sheet() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["LEFT"], ["RIGHT"]]})).unwrap();
    s.execute("home.alignLeft", json!({"range": "A1"})).unwrap();
    s.execute("home.alignRight", json!({"range": "A2"})).unwrap();
    let (ltr, _) = pdf_of(&mut s, json!({}));
    s.execute("view.rightToLeft", json!({"on": true})).unwrap();
    let (rtl, _) = pdf_of(&mut s, json!({}));
    let width = |label| gridcraft_pdf::text_width(Font::Helvetica, 11.0, label);
    let (left, right) = (width("LEFT"), width("RIGHT"));
    let ltr_gap = exported_text_x(&ltr, "RIGHT") + right - exported_text_x(&ltr, "LEFT");
    let rtl_gap = exported_text_x(&rtl, "RIGHT") + right - exported_text_x(&rtl, "LEFT");
    assert!((ltr_gap - rtl_gap).abs() < 0.01, "Left stays left of Right in the cell: {ltr_gap}, {rtl_gap}");
    assert!(exported_text_x(&rtl, "LEFT") + left < exported_text_x(&rtl, "RIGHT") + right);
}

#[test]
fn rtl_sheet_pdf_mirrors_cells_merges_headings_and_object_anchors() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["FIRST", "SECOND"], [null, "MERGED"]]})).unwrap();
    s.execute("home.mergeCenter", json!({"range": "B2:C2"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"printArea": "A1:D5", "headings": true, "gridlines": true, "left": 0.8, "right": 0.4})).unwrap();
    s.execute("insert.shape", json!({"kind": "rectangle", "at": "B4", "width": 128, "height": 30, "text": "OBJECT"})).unwrap();
    let (ltr, _) = pdf_of(&mut s, json!({}));
    s.execute("view.rightToLeft", json!({"on": true})).unwrap();
    let (rtl, _) = pdf_of(&mut s, json!({}));
    for label in ["FIRST", "SECOND", "MERGED", "A", "B", "C", "D", "1", "2", "OBJECT"] {
        let left = exported_text_x(&ltr, label);
        let right = exported_text_x(&rtl, label);
        let font_size = if ["A", "B", "C", "D", "1", "2"].contains(&label) { 9.0 } else { 11.0 };
        let width = gridcraft_pdf::text_width(Font::Helvetica, font_size, label);
        assert!((left + right + width - 612.0).abs() < 0.01, "{label}: {left}, {right}, {width}");
    }
    assert!(exported_text_x(&ltr, "FIRST") < exported_text_x(&ltr, "SECOND"));
    assert!(exported_text_x(&rtl, "FIRST") > exported_text_x(&rtl, "SECOND"));
    for (name, pdf) in [("ltr", ltr), ("rtl", rtl)] {
        let path = std::env::temp_dir().join(format!("gridcraft-print-direction-{name}-{}.pdf", std::process::id()));
        std::fs::write(&path, pdf).unwrap();
        eprintln!("Print direction PDF artifact: {}", path.display());
    }
}

#[test]
fn header_sections_split_join_and_field_names() {
    let spec = "&L&\"Arial,Bold\"Sales &&Co&CPage &P of &N&R&D";
    let parts = split_header_footer(spec);
    assert_eq!(parts, ["&\"Arial,Bold\"Sales &&Co".to_string(), "Page &P of &N".into(), "&D".into()]);
    assert_eq!(join_header_footer(&parts), spec);
    // Text before any section code is the centre section, as when printing.
    assert_eq!(split_header_footer("Report"), [String::new(), "Report".into(), String::new()]);
    assert_eq!(codes_to_fields("Page &P of &N, &A (&F) &&"), "Page &[Page] of &[Pages], &[Tab] (&[File]) &&");
    assert_eq!(fields_to_codes("Page &[Page] of &[Pages], &[Tab] (&[File]) &&"), "Page &P of &N, &A (&F) &&");
    // A dangling ampersand stays literal instead of eating the next section's code.
    assert_eq!(fields_to_codes("R&"), "R&&");
    let joined = join_header_footer(&[fields_to_codes("R&"), "x".into(), String::new()]);
    assert_eq!(split_header_footer(&joined)[0], "R&&");
    let cx = HfContext { page: 2, pages: 5, sheet: "Data".into(), ..Default::default() };
    let out = expand_header_footer(&join_header_footer(&[String::new(), fields_to_codes("&[Page] / &[Pages]"), fields_to_codes("&[Tab]")]), &cx);
    assert_eq!((out[1].text.as_str(), out[2].text.as_str()), ("2 / 5", "Data"));
    // Hostile input never panics.
    for t in ["&", "&\"", "&\"unterminated", "&&&", "&[Pag", "\u{1F600}&[Page]"] {
        let _ = join_header_footer(&split_header_footer(t));
        let _ = fields_to_codes(&codes_to_fields(t));
    }
}

#[test]
fn header_footer_date_follows_the_workbook_date_system() {
    let mut wb = Workbook::new();
    let date_1900 = hf_date_time(&wb).0;
    wb.date_system = gridcraft_core::DateSystem::D1904;
    assert_eq!(hf_date_time(&wb).0, date_1900);
}

#[test]
fn header_footer_section_edits_are_undoable_and_views_are_per_sheet() {
    let mut s = s();
    s.execute("pageLayout.headerFooter", json!({"header": "&LLeft&RRight"})).unwrap();
    let r = s.execute("pageLayout.headerFooter", json!({"part": "header", "section": "center", "text": "Page &[Page] of &[Pages]"})).unwrap();
    assert_eq!(r["header"], "&LLeft&CPage &P of &N&RRight");
    s.execute("pageLayout.headerFooter", json!({"part": "footer", "section": "right", "text": "&[Date]"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().print.footer, "&R&D");
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().print.header, "&LLeft&RRight");
    assert!(s.execute("pageLayout.headerFooter", json!({"part": "middle", "text": "x"})).is_err());
    assert!(s.execute("pageLayout.headerFooter", json!({"section": "top"})).is_err());
    let long = "x".repeat(1000);
    s.execute("pageLayout.headerFooter", json!({"part": "header", "section": "left", "text": long})).unwrap();
    assert!(s.doc().unwrap().wb.sheet(0).unwrap().print.header.chars().count() <= 255);
    // The view is per sheet and doesn't dirty a clean workbook.
    let mut fresh = Session::new();
    fresh.new_workbook();
    fresh.execute("home.insertSheet", json!({})).unwrap();
    fresh.doc_mut().unwrap().saved = fresh.doc().unwrap().wb.clone();
    fresh.execute("view.pageLayout", json!({"sheet": 0})).unwrap();
    let wb = &fresh.doc().unwrap().wb;
    assert_eq!((wb.sheet(0).unwrap().view, wb.sheet(1).unwrap().view), (SheetViewMode::PageLayout, SheetViewMode::Normal));
    assert!(!fresh.doc().unwrap().is_dirty(), "switching views is not an edit");
    s.execute("view.pageLayout", json!({"sheet": 0})).unwrap();
    s.execute("view.normal", json!({"sheet": 0})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().view, SheetViewMode::Normal);
    assert_eq!(s.execute("view.ruler", json!({"on": false})).unwrap()["on"], false);
    assert!(s.hide_ruler);
    assert_eq!(s.execute("view.ruler", json!({})).unwrap()["on"], true);
}

#[test]
fn page_count_300_rows_letter_portrait() {
    let mut s = s();
    let rows: Vec<Vec<Json>> = (1..=300).map(|i| vec![json!(i)]).collect();
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    // 684pt of printable height / 15pt rows = 45 rows per page → 7 pages.
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 7);
    assert!(pdf.starts_with(b"%PDF-1.7"));
    assert!(contains(&pdf, "/Count 7"));
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pages"], 7);
    assert_eq!(pv["pageList"][0]["rows"], "1:45");
    assert_eq!(pv["pageList"][1]["rows"], "46:90");
    assert_eq!(s.execute("file.printPreview", json!({"page": 7})).unwrap()["page"]["rows"], "271:300");
    assert!(s.execute("file.printPreview", json!({"page": 8})).is_err());
    // Landscape: 504pt / 15 = 33 rows per page → 10 pages.
    s.execute("pageLayout.pageSetup", json!({"orientation": "landscape"})).unwrap();
    assert_eq!(pdf_of(&mut s, json!({})).1, 10);
    // Fit to one page.
    assert_eq!(pdf_of(&mut s, json!({"fitToPage": true})).1, 1);
    s.execute("pageLayout.pageSetup", json!({"fitWidth": 1, "fitHeight": 2, "orientation": "portrait"})).unwrap();
    assert_eq!(pdf_of(&mut s, json!({})).1, 2);
    // Manual break and repeated title rows.
    s.execute("pageLayout.pageSetup", json!({"scale": 100, "rowBreaks": [11], "titleRows": "1:1"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pageList"][0]["rows"], "1:10");
    // Title row takes one line on later pages: 44 body rows.
    assert_eq!(pv["pageList"][1]["rows"], "11:54");
}

#[test]
fn wide_sheet_goes_down_then_over() {
    let mut s = s();
    let rows: Vec<Vec<Json>> = (0..60).map(|r| (0..15).map(|c| json!(r * 100 + c)).collect()).collect();
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    // 511.2pt / 48pt = 10 columns per page; 45 rows per page.
    assert_eq!(pv["pages"], 4);
    assert_eq!(pv["pageList"][0]["range"], "A1:J45");
    assert_eq!(pv["pageList"][1]["range"], "A46:J60");
    assert_eq!(pv["pageList"][2]["range"], "K1:O45");
}

/// The ranges of the printed pages, in print order.
fn page_ranges(s: &mut Session) -> Vec<String> {
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    let list = pv["pageList"].as_array().unwrap();
    assert_eq!(pv["pages"], list.len());
    for (i, page) in list.iter().enumerate() {
        assert_eq!(page["page"], i + 1);
        assert_eq!(page["pageOrder"], s.doc().unwrap().wb.active().unwrap().print.page_order.id());
    }
    list.iter().map(|p| p["range"].as_str().unwrap().to_string()).collect()
}

/// The content streams of an exported PDF's pages, in page order (pages without pictures are the
/// file's only streams).
fn pdf_pages(s: &mut Session) -> Vec<String> {
    let (pdf, pages) = pdf_of(s, json!({}));
    let text = String::from_utf8_lossy(&pdf);
    let streams: Vec<String> = text.split("endstream").filter(|part| part.contains("stream\n")).map(str::to_string).collect();
    assert_eq!(streams.len() as u64, pages);
    streams
}

/// The page order measured in Excel: print area A1:D4 with a row break before row 3 and a column
/// break before column C, so four pages two tall and two wide, each filled and labelled in its
/// own colour, with `Page &P of &N` in the footer.
fn two_by_two_pages() -> Session {
    let mut s = s();
    for (range, color, label) in
        [("A1:B2", "#FF0000", "red"), ("A3:B4", "#00FF00", "green"), ("C1:D2", "#0000FF", "blue"), ("C3:D4", "#FFFF00", "yellow")]
    {
        s.execute("home.fillColor", json!({"range": range, "color": color})).unwrap();
        s.execute("cell.set", json!({"cell": &range[..2], "input": label})).unwrap();
    }
    s.execute("pageLayout.pageSetup", json!({"printArea": "A1:D4", "rowBreaks": [3], "colBreaks": ["C"], "footer": "Page &P of &N"})).unwrap();
    s
}

/// The colour of each printed page, read from its fill and label; each page's footer must
/// number it in print order.
fn printed_colours(s: &mut Session) -> Vec<&'static str> {
    let pages = pdf_pages(s);
    let n = pages.len();
    pages
        .iter()
        .enumerate()
        .map(|(i, page)| {
            assert!(page.contains(&format!("(Page {} of {n}) Tj", i + 1)), "page {}: {page}", i + 1);
            let found: Vec<&str> = [("red", "1 0 0 rg"), ("green", "0 1 0 rg"), ("blue", "0 0 1 rg"), ("yellow", "1 1 0 rg")]
                .into_iter()
                .filter(|(label, fill)| page.contains(&format!("({label}) Tj")) && page.contains(&format!("\n{fill}\n")))
                .map(|(label, _)| label)
                .collect();
            assert_eq!(found.len(), 1, "page {}: {found:?}", i + 1);
            found[0]
        })
        .collect()
}

#[test]
fn page_order_sets_the_sequence_of_the_pages_as_measured_in_excel() {
    let mut s = two_by_two_pages();
    // Down, then over is the default: down the first column of pages, then the next.
    assert_eq!(s.doc().unwrap().wb.active().unwrap().print.page_order, PageOrder::DownThenOver);
    assert_eq!(s.execute("pageLayout.pageSetup", json!({})).unwrap()["page_order"], "downThenOver");
    let down = ["A1:B2", "A3:B4", "C1:D2", "C3:D4"];
    assert_eq!(page_ranges(&mut s), down);
    assert_eq!(printed_colours(&mut s), ["red", "green", "blue", "yellow"]);
    // Over, then down: across the first row of pages, then the next.
    let r = s.execute("pageLayout.pageSetup", json!({"pageOrder": "overThenDown"})).unwrap();
    assert_eq!(r["page_order"], "overThenDown");
    let over = ["A1:B2", "C1:D2", "A3:B4", "C3:D4"];
    assert_eq!(page_ranges(&mut s), over);
    assert_eq!(printed_colours(&mut s), ["red", "blue", "green", "yellow"]);
    assert_eq!(s.execute("file.printPreview", json!({"page": 2})).unwrap()["page"]["range"], "C1:D2");
    // One undo step.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(page_ranges(&mut s), down);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(page_ranges(&mut s), over);
    // Anything but the two orders is refused and changes nothing, even next to a good value.
    for bad in [json!("sideways"), json!("OverThenDown"), json!(""), json!(2), json!(null), json!(true), json!(["downThenOver"])] {
        let e = s.execute("pageLayout.pageSetup", json!({"pageOrder": bad, "orientation": "landscape"})).unwrap_err();
        assert!(e.to_string().contains("pageOrder"), "{bad}: {e}");
    }
    let pr = &s.doc().unwrap().wb.active().unwrap().print;
    assert_eq!((pr.page_order, pr.orientation), (PageOrder::OverThenDown, Orientation::Portrait));
    assert!(s.take_ui_requests().is_empty(), "a programmatic call never opens a dialog");
    // First-page and odd/even headers go by the printed sequence too.
    s.execute(
        "pageLayout.headerFooter",
        json!({"header": "&COdd &P", "evenHeader": "&CEven &P", "firstHeader": "&CCover", "differentFirst": true, "differentOddEven": true}),
    )
    .unwrap();
    let pages = pdf_pages(&mut s);
    for (page, (header, label)) in pages.iter().zip([("Cover", "red"), ("Even 2", "blue"), ("Odd 3", "green"), ("Even 4", "yellow")]) {
        assert!(page.contains(&format!("({header}) Tj")) && page.contains(&format!("({label}) Tj")), "{header}: {page}");
    }
    s.execute("pageLayout.pageSetup", json!({"pageOrder": "downThenOver"})).unwrap();
    assert_eq!(page_ranges(&mut s), down);
    let pages = pdf_pages(&mut s);
    for (page, (header, label)) in pages.iter().zip([("Cover", "red"), ("Even 2", "green"), ("Odd 3", "blue"), ("Even 4", "yellow")]) {
        assert!(page.contains(&format!("({header}) Tj")) && page.contains(&format!("({label}) Tj")), "{header}: {page}");
    }
}

#[test]
fn page_order_without_breaks_and_with_print_titles() {
    let mut s = s();
    // Every cell shows its own address: 60 rows and 15 columns are two pages tall and two wide.
    let rows: Vec<Vec<Json>> = (1..=60).map(|r| (0..15).map(|c| json!(format!("{}{r}", gridcraft_core::col_to_letters(c)))).collect()).collect();
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    for titles in [false, true] {
        if titles {
            s.execute("pageLayout.pageSetup", json!({"titleRows": "1:1", "titleCols": "A:A"})).unwrap();
        }
        s.execute("pageLayout.pageSetup", json!({"pageOrder": "downThenOver"})).unwrap();
        let down = page_ranges(&mut s);
        if !titles {
            assert_eq!(down, ["A1:J45", "A46:J60", "K1:O45", "K46:O60"]);
        }
        s.execute("pageLayout.pageSetup", json!({"pageOrder": "overThenDown"})).unwrap();
        let over = page_ranges(&mut s);
        assert_eq!(over, [down[0].clone(), down[2].clone(), down[1].clone(), down[3].clone()], "titles: {titles}");
        // Each printed page starts with its own top-left cell; the title row and column (A1 is in
        // both) repeat on every page in either order.
        for (order, ranges) in [("overThenDown", &over), ("downThenOver", &down)] {
            s.execute("pageLayout.pageSetup", json!({"pageOrder": order})).unwrap();
            for (i, (page, range)) in pdf_pages(&mut s).iter().zip(ranges.iter()).enumerate() {
                let top_left = range.split(':').next().unwrap();
                assert!(page.contains(&format!("({top_left}) Tj")), "{order} page {}: no {top_left}", i + 1);
                assert_eq!(page.contains("(A1) Tj"), titles || i == 0, "{order} page {}, titles: {titles}", i + 1);
            }
        }
    }
}

#[test]
fn first_and_even_pages_print_their_own_headers() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["a"], ["b"], ["c"], ["d"], ["e"], ["f"]]})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"rowBreaks": [2, 4]})).unwrap();
    let r = s
        .execute(
            "pageLayout.headerFooter",
            json!({"header": "&COdd &P", "evenHeader": "&CEven &P", "firstHeader": "&CCover", "differentFirst": true, "differentOddEven": true}),
        )
        .unwrap();
    assert_eq!(r["firstHeader"], "&CCover");
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 3);
    assert!(contains(&pdf, "(Cover) Tj") && contains(&pdf, "(Even 2) Tj") && contains(&pdf, "(Odd 3) Tj"));
    assert!(!contains(&pdf, "(Odd 1) Tj"), "the first page has its own header");
    // One section of the even-page footer, edited in place.
    s.execute("pageLayout.headerFooter", json!({"page": "even", "part": "footer", "section": "right", "text": "&[Tab]"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().print.even_footer, "&R&A");
    assert!(s.execute("pageLayout.headerFooter", json!({"page": "last", "part": "header", "text": "x"})).is_err());
    // Turned off, every page prints the odd header again.
    s.execute("pageLayout.headerFooter", json!({"differentFirst": false, "differentOddEven": false})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&pdf, "(Odd 1) Tj") && contains(&pdf, "(Odd 2) Tj") && !contains(&pdf, "(Cover) Tj"));
}

/// The y position of the first `(text) Tj` in a PDF (PDF space: larger is higher on the page).
fn text_y(pdf: &[u8], text: &str) -> Option<f32> {
    let s = String::from_utf8_lossy(pdf);
    let before = &s[..s.find(&format!("({text}) Tj"))?];
    let tm = before.rfind(" Tm")?;
    before[..tm].rsplit([' ', '\n']).next()?.parse().ok()
}

/// The x position and font size of the first `(text) Tj` in a PDF.
fn text_at(pdf: &[u8], text: &str) -> Option<(f32, f32)> {
    let s = String::from_utf8_lossy(pdf);
    let before = &s[..s.find(&format!("({text}) Tj"))?];
    let tf = before.rfind(" Tf")?;
    let size = before[..tf].rsplit(' ').next()?.parse().ok()?;
    let tm = before.rfind(" Tm")?;
    let mut nums = before[..tm].rsplit([' ', '\n']);
    let _y = nums.next()?;
    let x = nums.next()?.parse().ok()?;
    Some((x, size))
}

#[test]
fn headers_scale_with_the_sheet_and_align_with_its_margins_unless_turned_off() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"scale": 50, "left": 1.5, "right": 1.5})).unwrap();
    s.execute("pageLayout.headerFooter", json!({"header": "&LLeft&C&14Middle"})).unwrap();
    // Both on (the default): the text prints at half size, from the 1.5-inch left margin.
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert_eq!(text_at(&pdf, "Left"), Some((108.0, 5.0)));
    assert_eq!(text_at(&pdf, "Middle").map(|t| t.1), Some(7.0));
    let r = s.execute("pageLayout.headerFooter", json!({"scaleWithDoc": false, "alignWithMargins": false})).unwrap();
    assert_eq!((&r["scaleWithDoc"], &r["alignWithMargins"]), (&json!(false), &json!(false)));
    // Both off: full size, 0.7 inch from the paper's left edge.
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert_eq!(text_at(&pdf, "Left"), Some((50.4, 10.0)));
    assert_eq!(text_at(&pdf, "Middle").map(|t| t.1), Some(14.0));
    s.execute("edit.undo", json!({})).unwrap();
    let pr = &s.doc().unwrap().wb.sheet(0).unwrap().print;
    assert!(pr.hf_scale_with_doc && pr.hf_align_with_margins);
}

#[test]
fn pdf_prints_cjk_text_instead_of_question_marks() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["签字清单", 2]]})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(!contains(&pdf, "(????) Tj"), "CJK cell printed as (????) Tj");
    assert!(contains(&pdf, "<7B7E5B576E055355> Tj"));
    assert!(contains(&pdf, "(2) Tj"));
}

fn print_error_fixture() -> Session {
    let mut s = s();
    for (cell, input) in [("A1", "=1/0"), ("A2", "#REF!"), ("A3", "'#DIV/0!"), ("A4", "42")] {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    s
}

#[test]
fn pdf_print_error_modes_change_only_error_values() {
    use gridcraft_core::CellError;
    use gridcraft_model::ErrorPrintMode;

    let mut s = print_error_fixture();
    let at = |row| CellRef::new(row, 0);
    let cells = |s: &Session| {
        let sheet = s.doc().unwrap().wb.sheet(0).unwrap();
        (0..4).map(|row| sheet.value(at(row))).collect::<Vec<_>>()
    };
    let before = cells(&s);
    assert_eq!(before, [Value::Error(CellError::Div0), Value::Error(CellError::Ref), Value::text("#DIV/0!"), Value::Number(42.0)]);
    for (mode, div, reference, dash, na) in [
        (None, 2, 1, 0, 0),
        (Some(ErrorPrintMode::Displayed), 2, 1, 0, 0),
        (Some(ErrorPrintMode::Blank), 1, 0, 0, 0),
        (Some(ErrorPrintMode::Dash), 1, 0, 2, 0),
        (Some(ErrorPrintMode::Na), 1, 0, 0, 2),
    ] {
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap().print.error_print_mode = mode;
        let (pdf, pages) = pdf_of(&mut s, json!({}));
        let operators = String::from_utf8_lossy(&pdf);
        let count = |fragment: &str| operators.matches(fragment).count();
        assert_eq!(pages, 1);
        assert_eq!(
            [count("(#DIV/0!) Tj"), count("(#REF!) Tj"), count("(--) Tj"), count("(#N/A) Tj"), count("(42) Tj")],
            [div, reference, dash, na, 1],
            "{mode:?}"
        );
        assert_eq!(cells(&s), before);
    }
}

#[test]
fn print_error_modes_use_the_effective_text_at_a_page_boundary() {
    use gridcraft_model::ErrorPrintMode;

    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "Keep this on page one"})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "=1/0"})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "A:A", "width": 630})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "B:B", "width": 44})).unwrap();
    s.execute("home.fontSize", json!({"range": "B1", "size": 12})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"paper": "Letter", "left": 0.7, "right": 0.7})).unwrap();

    // A:B fits on Letter. The displayed error overflows B and adds an empty page for C.
    // The shorter replacement text fits, and the blank case draws no error text at all.
    for (mode, expected, text) in [
        (ErrorPrintMode::Displayed, 2, Some("#DIV/0!")),
        (ErrorPrintMode::Blank, 1, None),
        (ErrorPrintMode::Dash, 1, Some("--")),
        (ErrorPrintMode::Na, 1, Some("#N/A")),
    ] {
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap().print.error_print_mode = Some(mode);
        let preview = s.execute("file.printPreview", json!({})).unwrap();
        let (pdf, pages) = pdf_of(&mut s, json!({}));
        assert_eq!(preview["pages"], json!(expected), "{mode:?}");
        assert_eq!(preview["pageList"][0]["range"], "A1:B1");
        assert_eq!(pages, expected, "{mode:?}");
        for candidate in ["#DIV/0!", "--", "#N/A"] {
            assert_eq!(contains(&pdf, &format!("({candidate}) Tj")), text == Some(candidate), "{mode:?}");
        }
    }
}

#[test]
fn native_json_print_na_writes_canonical_spelling_and_reads_the_legacy_alias() {
    use gridcraft_model::ErrorPrintMode;

    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().print.error_print_mode = Some(ErrorPrintMode::Na);
    let saved = |workbook: &Workbook| -> Json { serde_json::from_slice(&crate::io::save_bytes(workbook, "book.json").unwrap()).unwrap() };
    let mut json = saved(&wb);
    assert_eq!(json["sheets"][0]["print"]["error_print_mode"], "NA");
    for spelling in ["NA", "na"] {
        json["sheets"][0]["print"]["error_print_mode"] = json!(spelling);
        let (reopened, warnings) = crate::io::open_bytes("book.json", &serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(reopened.sheet(0).unwrap().print.error_print_mode, Some(ErrorPrintMode::Na));
        assert_eq!(saved(&reopened)["sheets"][0]["print"]["error_print_mode"], "NA");
    }
}

#[test]
fn pdf_formula_view_shows_the_formula_and_applies_error_modes_to_a_literal_error() {
    use gridcraft_model::ErrorPrintMode;

    let mut s = print_error_fixture();
    s.execute("formulas.showFormulas", json!({"on": true})).unwrap();
    for (mode, literal) in [
        (None, [1, 0, 0]),
        (Some(ErrorPrintMode::Displayed), [1, 0, 0]),
        (Some(ErrorPrintMode::Blank), [0, 0, 0]),
        (Some(ErrorPrintMode::Dash), [0, 1, 0]),
        (Some(ErrorPrintMode::Na), [0, 0, 1]),
    ] {
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap().print.error_print_mode = mode;
        let (pdf, pages) = pdf_of(&mut s, json!({}));
        let operators = String::from_utf8_lossy(&pdf);
        let count = |fragment: &str| operators.matches(fragment).count();
        assert_eq!(pages, 1);
        assert_eq!([count("(=1/0) Tj"), count("(#DIV/0!) Tj"), count("(42) Tj")], [1, 1, 1], "{mode:?}");
        assert_eq!([count("(#REF!) Tj"), count("(--) Tj"), count("(#N/A) Tj")], literal, "{mode:?}");
    }
}

#[test]
fn pdf_contains_text_and_header_codes_expand() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Quarterly Report", null], ["Total", 1234.5]]})).unwrap();
    s.execute("home.bold", json!({"range": "A1"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"header": "&LLeft &A&CMiddle&RPage &P of &N", "footer": "&C&F", "gridlines": true, "headings": true}))
        .unwrap();
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 1);
    assert!(contains(&pdf, "(Quarterly Report) Tj"));
    assert!(contains(&pdf, "(1234.5) Tj"));
    assert!(contains(&pdf, "(Left Sheet1) Tj"));
    assert!(contains(&pdf, "(Page 1 of 1) Tj"));
    assert!(contains(&pdf, "(Book1) Tj"));
    assert!(contains(&pdf, "/Helvetica-Bold"));
    let cx = HfContext {
        page: 3,
        pages: 9,
        sheet: "Data".into(),
        file: "b.xlsx".into(),
        date: "1/2/2026".into(),
        time: "9:00 AM".into(),
        ..Default::default()
    };
    let [l, c, r] = expand_header_footer("&L&\"Arial,Bold\"&A &D&C&14&BTitle && more&RP&P+1/&N &T", &cx);
    assert_eq!(l.text, "Data 1/2/2026");
    assert!(l.bold);
    assert_eq!(c.text, "Title & more");
    assert!(c.bold);
    assert_eq!(c.size, Some(14.0));
    assert_eq!(r.text, "P4/9 9:00 AM");
    assert_eq!(expand_header_footer("plain", &cx)[1].text, "plain");
    assert_eq!(expand_header_footer("&", &cx)[1].text, "");
    // A megabyte sheet name repeated by 5,000 `&A` codes stops at the section's 64 KiB.
    let long = HfContext { sheet: "S".repeat(1024 * 1024), ..cx };
    let [_, c, _] = expand_header_footer(&"&A".repeat(5_000), &long);
    assert!(c.text.is_empty(), "the name alone is over the limit");
    let short = HfContext { sheet: "S".repeat(1000), ..Default::default() };
    assert_eq!(expand_header_footer(&"&A".repeat(5_000), &short)[1].text.len(), 65_000);
}

#[test]
fn conditional_number_format_prints() {
    // #1163: a rule's number format replaces the cell's own, whether that is General or not;
    // cells the rule doesn't match keep theirs.
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1], [3], [4]]})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A3", "code": "0.0"})).unwrap();
    let rule = json!({"type": "cellIs", "operator": "greater", "value": "2", "style": {"num_fmt": "0.00"}});
    s.execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": rule})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&pdf, "(1) Tj"), "an unmatched cell keeps General");
    assert!(contains(&pdf, "(3.00) Tj") && !contains(&pdf, "(3) Tj"), "General cell under the rule");
    assert!(contains(&pdf, "(4.00) Tj") && !contains(&pdf, "(4.0) Tj"), "formatted cell under the rule");
}

#[test]
fn pdf_uses_indexed_number_format_palette_color() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "42"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A1", "format": "[Color4]0"})).unwrap();
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 1);
    assert!(contains(&pdf, "0 1 0 rg"), "expected indexed Color4 green in PDF text stream");
}

#[test]
fn export_writes_file() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "B2", "input": "hello"})).unwrap();
    let dir = std::env::temp_dir().join(format!("gridcraft-print-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("out.pdf");
    let r = s.execute("file.exportPdf", json!({"path": path.to_str().unwrap()})).unwrap();
    assert_eq!(r["pages"], 1);
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(contains(&bytes, "(hello) Tj"));
    let _ = std::fs::remove_dir_all(&dir);
    let r = s.execute("file.print", json!({})).unwrap();
    assert!(r["base64"].as_str().unwrap().len() > 100);
}

#[test]
fn save_as_pdf_writes_a_pdf_and_keeps_the_workbook_file() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "B2", "input": "hello"})).unwrap();
    let dir = std::env::temp_dir().join(format!("gridcraft-save-pdf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Out.PDF");
    let r = s.execute("file.saveAs", json!({"path": path.to_str().unwrap()})).unwrap();
    assert_eq!(r["pages"], 1);
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(contains(&bytes, "(hello) Tj"));
    // The PDF is a print, not the workbook's file: Save still asks where to put the workbook.
    let d = s.doc().unwrap();
    assert!(d.path.is_none() && d.is_dirty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rich_sheet_renders() {
    let mut s = Session::new();
    s.execute("file.new", json!({"sample": "sales"})).unwrap();
    s.execute("range.setValues", json!({"range": "H1", "values": [["A long piece of text that overflows into neighbours"]]})).unwrap();
    s.execute("cell.set", json!({"cell": "H3", "input": "Wrapped text across several lines in a narrow cell"})).unwrap();
    s.execute("home.wrapText", json!({"range": "H3"})).unwrap();
    s.execute("selection.set", json!({"range": "J5:K6"})).unwrap();
    s.execute("home.mergeCenter", json!({})).unwrap();
    s.execute("cell.set", json!({"cell": "J5", "input": "Merged"})).unwrap();
    s.execute("home.borders", json!({"range": "J5:K6", "preset": "outside", "style": "thick"})).unwrap();
    let (pdf, pages) = pdf_of(&mut s, json!({"sheets": "all"}));
    assert!(pages >= 1);
    assert!(contains(&pdf, "(Merged) Tj"));
    assert!(contains(&pdf, "(A long piece of text that overflows into neighbours) Tj"));
}

#[test]
fn charts_and_images_are_drawn() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Fruit", "Qty"], ["Apples", 3], ["Pears", 5]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:B3", "type": "pie"})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:B3"})).unwrap();
    // A 2×2 PNG with transparency.
    let mut png = Vec::new();
    let img = image::RgbaImage::from_raw(2, 2, vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 255, 0, 0, 0, 0]).unwrap();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let d = s.doc_mut().unwrap();
    let wb = std::sync::Arc::make_mut(&mut d.wb);
    let id = wb.next_object_id();
    wb.sheet_mut(0).unwrap().images.push(Image {
        id,
        anchor: Anchor { cell: CellRef::new(5, 5), dx: 0.0, dy: 0.0, width: 40.0, height: 40.0, mode: gridcraft_model::AnchorMode::MoveAndSize },
        data: png.into(),
        mime: "image/png".into(),
        alt: String::new(),
    });
    let charts = s.doc().unwrap().wb.active().unwrap().charts.len();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&pdf, "/Subtype /Image"));
    assert!(contains(&pdf, "/SMask"));
    if charts > 0 {
        assert!(contains(&pdf, "(Apples) Tj") || contains(&pdf, "(Qty) Tj"));
    }
}

/// Bytes of pixel data the pages of a PDF hold: 3 per RGB pixel plus 1 per soft-mask pixel, for
/// every image each page references. The writer shares identical images across pages, but each
/// page kept its own copy while the document was built, so a shared image counts once per page.
fn image_bytes(pdf: &[u8]) -> u64 {
    let text = String::from_utf8_lossy(pdf);
    let num_after = |s: &str, key: &str| -> u64 {
        let at = s.find(key).unwrap() + key.len();
        s[at..].split_whitespace().next().unwrap().parse().unwrap()
    };
    // Object id → (pixel bytes, soft mask id).
    let mut images = std::collections::HashMap::new();
    let mut pages = vec![];
    for obj in text.split("endobj").filter(|o| o.contains(" 0 obj")) {
        let head = &obj[..obj.find(" 0 obj").unwrap()];
        let id: u64 = head.split_whitespace().last().unwrap().parse().unwrap();
        let dict = &obj[..obj.find(">>").unwrap_or(obj.len())];
        if dict.contains("/Subtype /Image") {
            let bytes = num_after(dict, "/Width ") * num_after(dict, "/Height ") * if dict.contains("/DeviceRGB") { 3 } else { 1 };
            let smask = dict.contains("/SMask ").then(|| num_after(dict, "/SMask "));
            images.insert(id, (bytes, smask));
        } else if obj.contains("/Type /Page /Parent") {
            pages.push(obj);
        }
    }
    let with_mask = |id: u64| -> u64 {
        let (bytes, smask) = images[&id];
        bytes + smask.map_or(0, |m| images[&m].0)
    };
    pages
        .iter()
        .filter_map(|page| page.find("/XObject << ").map(|at| &page[at + "/XObject << ".len()..]))
        .map(|refs| {
            let refs = &refs[..refs.find(">>").unwrap()];
            let tokens: Vec<&str> = refs.split_whitespace().collect();
            tokens.chunks(4).map(|c| with_mask(c[1].parse().unwrap())).sum::<u64>()
        })
        .sum()
}

/// A picture anchored across many pages keeps no more copies in the PDF than the image budget
/// allows, and the export still succeeds.
#[test]
fn picture_copies_across_pages_stay_within_the_image_budget() {
    // Each page a picture overlaps kept its own decoded copy in the PDF with no document-wide
    // bound: a 3 KB workbook with one tall picture reached 2 GiB before running out of pages.
    let mut s = s();
    let mut png = Vec::new();
    let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([10, 120, 200, 255]));
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "Title"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"titleRows": "1:1"})).unwrap();
    let d = s.doc_mut().unwrap();
    let wb = std::sync::Arc::make_mut(&mut d.wb);
    let id = wb.next_object_id();
    let sh = wb.sheet_mut(0).unwrap();
    // A floating picture over some 20 pages, and a cell picture in the title row on every page.
    sh.images.push(Image {
        id,
        anchor: Anchor { cell: CellRef::new(1, 1), dx: 0.0, dy: 0.0, width: 200.0, height: 19_990.0, mode: gridcraft_model::AnchorMode::MoveAndSize },
        data: std::sync::Arc::new(png.clone()),
        mime: "image/png".into(),
        alt: String::new(),
    });
    // `set_picture` gives C1 the cell value `draw_block` needs to reach the picture at all.
    sh.set_picture(CellRef::new(0, 2), std::sync::Arc::new(CellPicture { data: png, mime: "image/png".into(), alt: String::new() }));
    let d = s.doc().unwrap();
    let lays = layouts(&d.wb, &PrintOptions::from_params(&json!({}), "file.exportPdf").unwrap());

    let RenderedPdf { bytes: full, pages, .. } = render_pdf(&d.wb, &lays, "t", "").unwrap();
    assert!(pages >= 15, "{pages} pages");
    // Within the default budget every page draws (and holds while the PDF is built) its own copy.
    // Identical copies are written to the file once, so the draws are what to count.
    let draws = |pdf: &[u8]| String::from_utf8_lossy(pdf).matches(" Do Q").count();
    let full_draws = draws(&full);
    // The cell picture, on its own: the same render without it draws one picture fewer per page.
    let mut floating_only = (*d.wb).clone();
    floating_only.sheet_mut(0).unwrap().cell_pictures.clear();
    let floating_draws = draws(&render_pdf(&floating_only, &lays, "t", "").unwrap().bytes);
    assert!(floating_draws >= pages - 1, "{floating_draws} floating picture draws on {pages} pages");
    assert_eq!(full_draws - floating_draws, pages, "the title-row cell picture draws once on each of {pages} pages");

    // 64×64 RGB is 12,288 bytes: a 64 KiB budget holds a handful of page copies, not one per page.
    let budget = 64 * 1024;
    let RenderedPdf { bytes: capped, pages: capped_pages, .. } = render_pdf_with_image_budget(&d.wb, &lays, "t", "", budget, 1..=usize::MAX).unwrap();
    assert_eq!(capped_pages, pages, "pages past the budget still print, without the pictures");
    let capped_draws = draws(&capped);
    assert!((1..full_draws / 2).contains(&capped_draws), "{capped_draws} of {full_draws} picture draws kept with a {budget}-byte budget");
    let kept = image_bytes(&capped);
    assert!((1..=budget).contains(&kept), "{kept} bytes of images kept with a {budget}-byte budget");
    assert!(contains(&capped, "%%EOF"));
}

#[test]
fn draft_print_omits_graphics_but_keeps_text_and_page_setup() {
    let mut s = s();
    for (cell, input) in [("A1", "Print text alpha"), ("A12", "Print text omega")] {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    s.execute("pageLayout.pageSetup", json!({"paper": "A4", "orientation": "landscape", "printArea": "A1:J13"})).unwrap();
    s.execute("home.fillColor", json!({"range": "H10", "color": "#DDEEAA"})).unwrap();
    s.execute("insert.shape", json!({"kind": "rectangle", "at": "F6", "width": 75, "height": 50, "fill": "#EE3366"})).unwrap();
    let mut png = Vec::new();
    let img = image::RgbaImage::from_pixel(22, 15, image::Rgba([0, 85, 211, 255]));
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let id = wb.next_object_id();
    let sh = wb.sheet_mut(0).unwrap();
    sh.images.push(Image {
        id,
        anchor: Anchor { cell: CellRef::new(2, 2), width: 85.0, height: 45.0, ..Default::default() },
        data: std::sync::Arc::new(png.clone()),
        mime: "image/png".into(),
        alt: String::new(),
    });
    sh.set_picture(CellRef::new(8, 2), std::sync::Arc::new(CellPicture { data: png, mime: "image/png".into(), alt: String::new() }));
    for draft in [false, true, false] {
        s.execute("pageLayout.pageSetup", json!({"draft": draft})).unwrap();
        let (pdf, pages) = pdf_of(&mut s, json!({}));
        assert_eq!(pages, 1);
        for unchanged in ["/MediaBox [0 0 841.89 595.28]", "(Print text alpha) Tj", "(Print text omega) Tj", "0.867 0.933 0.667 rg"] {
            assert!(contains(&pdf, unchanged), "{unchanged}");
        }
        // The floating and the cell picture have a Draft check each; this count fails without either.
        assert_eq!(String::from_utf8_lossy(&pdf).matches(" Do Q").count(), if draft { 0 } else { 2 }, "pictures drawn with draft {draft}");
        // Not a check that the picture is omitted (the count is): an omitted cell picture must not
        // fall through to the text branch, which would print its fallback value.
        assert!(!contains(&pdf, "(#VALUE!) Tj"), "the cell picture printed its fallback value with draft {draft}");
        assert_eq!(contains(&pdf, "0.933 0.2 0.4 rg"), !draft);
        let sh = s.doc().unwrap().wb.active().unwrap();
        assert_eq!((sh.images.len(), sh.shapes.len(), sh.cell_pictures.len()), (1, 1, 1));
    }
}

#[test]
fn draft_print_omits_gridlines_and_keeps_the_gridlines_option() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "Grid text"})).unwrap();
    s.execute("cell.set", json!({"cell": "B3", "input": "Merged text"})).unwrap();
    // A merged block outlines itself with the gridlines; its cells' own borders are not gridlines.
    s.execute("home.mergeCells", json!({"range": "B3:C4"})).unwrap();
    s.execute("home.borders", json!({"range": "A6:B6", "preset": "outside", "style": "thick"})).unwrap();
    let mut print = |gridlines: bool, draft: bool| {
        s.execute("pageLayout.pageSetup", json!({"gridlines": gridlines, "draft": draft})).unwrap();
        let out = s.execute("file.print", json!({})).unwrap();
        assert_eq!(s.doc().unwrap().wb.active().unwrap().print.gridlines, gridlines, "printing keeps the option");
        crate::io::base64_decode(out["base64"].as_str().unwrap()).unwrap()
    };
    let strokes = |pdf: &[u8]| String::from_utf8_lossy(pdf).lines().filter(|l| l.ends_with(" S")).map(str::to_string).collect::<Vec<_>>();
    let plain = print(false, false);
    let normal = print(true, false);
    let draft = print(true, true);
    for pdf in [&plain, &normal, &draft] {
        assert!(contains(pdf, "(Grid text) Tj") && contains(pdf, "(Merged text) Tj"));
    }
    assert!(!strokes(&plain).is_empty(), "the cell borders print");
    assert!(strokes(&normal).len() > strokes(&plain).len(), "a normal print draws the gridlines");
    assert_eq!(strokes(&draft), strokes(&plain), "Draft draws the borders and no gridlines");
    assert!(draft == print(false, true), "in Draft the gridlines option changes nothing on the page");
    assert!(print(true, false) == normal, "clearing Draft prints the gridlines again");
}

#[test]
fn draft_print_only_grows_the_automatic_range_for_printed_drawings() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "Keep this on page one"})).unwrap();
    s.execute("insert.shape", json!({"kind": "rectangle", "at": "B141", "width": 45, "height": 25, "fill": "#EE3366"})).unwrap();
    let preview = |s: &mut Session| s.execute("file.printPreview", json!({})).unwrap()["pages"].as_u64().unwrap();

    let ordinary = preview(&mut s);
    assert!(ordinary > 1, "the outlying shape expands the ordinary print area");
    assert_eq!(pdf_of(&mut s, json!({})).1, ordinary);
    s.execute("pageLayout.pageSetup", json!({"draft": true})).unwrap();
    assert_eq!(preview(&mut s), 1);
    let (draft, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 1);
    assert!(contains(&draft, "(Keep this on page one) Tj"));
    assert!(!contains(&draft, "0.933 0.2 0.4 rg"));
    assert_eq!(s.doc().unwrap().wb.active().unwrap().shapes.len(), 1);

    s.execute("pageLayout.pageSetup", json!({"printArea": "A1:B145"})).unwrap();
    let explicit = preview(&mut s);
    assert!(explicit > 1, "Draft honors the explicit print area");
    assert_eq!(pdf_of(&mut s, json!({})).1, explicit);
    s.execute("pageLayout.pageSetup", json!({"draft": false, "printArea": ""})).unwrap();
    assert_eq!(preview(&mut s), ordinary);
    assert_eq!(pdf_of(&mut s, json!({})).1, ordinary);
}

#[test]
fn workbook_draft_print_skips_object_only_sheets_and_keeps_one_blank_fallback() {
    let mut s = s();
    s.execute("insert.shape", json!({"kind": "rectangle", "at": "B141", "width": 45, "height": 25, "fill": "#EE3366"})).unwrap();
    let sheet = s.doc().unwrap().wb.active().unwrap();
    assert!(sheet.used_range().is_none(), "the shape is the only content");
    let name = sheet.name.clone();
    let book = json!({"sheets": "all"});
    let ordinary = s.execute("file.printPreview", book.clone()).unwrap();
    assert_eq!(ordinary["pageList"][0]["sheet"], name.as_str());
    assert_ne!(ordinary["pageList"][0]["range"], "A1");

    s.execute("pageLayout.pageSetup", json!({"draft": true})).unwrap();
    let fallback = s.execute("file.printPreview", book.clone()).unwrap();
    assert_eq!(fallback["pages"], 1);
    assert_eq!(fallback["pageList"][0]["sheet"], name.as_str());
    assert_eq!(fallback["pageList"][0]["range"], "A1");

    s.execute("home.insertSheet", json!({"name": "Text"})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "Visible sheet text"})).unwrap();
    let preview = s.execute("file.printPreview", book.clone()).unwrap();
    assert_eq!(preview["pages"], 1);
    assert_eq!(preview["pageList"][0]["sheet"], "Text");
    let (pdf, pages) = pdf_of(&mut s, book);
    assert_eq!(pages, 1);
    assert!(contains(&pdf, "(Visible sheet text) Tj"));
    assert_eq!(s.doc().unwrap().wb.sheet(0).unwrap().shapes.len(), 1);
}

#[test]
fn page_setup_edits_settings() {
    let mut s = s();
    let r = s
        .execute(
            "pageLayout.pageSetup",
            json!({"paper": "A4", "orientation": "landscape", "margins": {"left": 1, "top": 0.5}, "right": 0.25, "centerH": true, "printArea": "A1:D20", "titleRows": "1:2", "titleCols": "A:A", "colBreaks": ["C"]}),
        )
        .unwrap();
    assert_eq!(r["paper"], "A4");
    assert_eq!(r["orientation"], "Landscape");
    assert_eq!(r["margins"][0], 1.0);
    assert_eq!(r["margins"][1], 0.25);
    assert_eq!(r["margins"][2], 0.5);
    assert_eq!(r["center_h"], true);
    assert_eq!(r["title_rows"], json!([0, 1]));
    assert_eq!(r["col_breaks"], json!([2]));
    let sh = s.doc().unwrap().wb.active().unwrap().print.clone();
    assert_eq!(sh.print_area, RangeRef::parse("A1:D20"));
    s.execute("pageLayout.pageSetup", json!({"printArea": ""})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().print.print_area, None);
    assert!(s.execute("pageLayout.pageSetup", json!({"paper": "Napkin"})).is_err());
    assert!(s.execute("pageLayout.pageSetup", json!({"orientation": "sideways"})).is_err());
    // Undoable as one step.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.doc().unwrap().wb.active().unwrap().print.print_area.is_some());
}

#[test]
fn page_setup_keeps_explicit_fit_dimensions_when_enabled() {
    let mut s = s();
    let settings = s.execute("pageLayout.pageSetup", json!({"fitToPage": true, "fitWidth": 1, "fitHeight": 0})).unwrap();
    assert_eq!(settings["fit_to"], json!([1, 0]));

    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (reopened, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    assert_eq!(reopened.active().unwrap().print.fit_to, Some((1, 0)));

    let settings = s.execute("pageLayout.pageSetup", json!({"fitToPage": true, "fitWidth": 2})).unwrap();
    assert_eq!(settings["fit_to"], json!([2, 0]));
    let settings = s.execute("pageLayout.pageSetup", json!({"fitToPage": true})).unwrap();
    assert_eq!(settings["fit_to"], json!([1, 1]));
    let settings = s.execute("pageLayout.pageSetup", json!({"fitToPage": false, "fitHeight": 0})).unwrap();
    assert!(settings["fit_to"].is_null());
}

/// The Japanese paper sizes are the JIS ones: `B4`/`B5`/`B6` changed meaning from ISO, and the
/// ISO B series stays reachable by name. The postcards and envelopes are the JIS sizes too.
#[test]
fn japanese_paper_sizes_are_jis() {
    for (name, w, h) in [
        ("A4", 595.28, 841.89), // unchanged
        ("A2", 1190.55, 1683.78),
        ("a1", 1683.78, 2383.94),
        ("A0", 2383.94, 3370.39),
        ("B4", 728.50, 1031.81),
        ("B5", 515.91, 728.50),
        ("B6", 362.83, 515.91),
        ("B4 (JIS)", 728.50, 1031.81),
        ("b5-jis", 515.91, 728.50),
        ("B4 (ISO)", 708.66, 1000.63),
        ("B5 (ISO)", 498.90, 708.66),
        ("B6 (ISO)", 354.33, 498.90),
        ("A6", 297.64, 419.53),
        ("Japanese Postcard", 283.46, 419.53),
        ("japanese double postcard", 419.53, 566.93),
        ("Japanese Envelope #3", 340.16, 666.14),
        ("chou #4", 255.12, 581.10),
        ("Japanese Envelope Kaku #2", 680.31, 941.10),
        ("kaku #3", 612.28, 785.20),
    ] {
        let got = paper_size(name);
        assert!((got.0 - w).abs() < 0.01 && (got.1 - h).abs() < 0.01, "{name}: {got:?}");
    }
    // 長形4号 is 90×205 mm (90×225 mm is 長形40号), so its height is 205 mm = 581.10 pt — not the
    // 225 mm it once had.
    let chou4 = paper_size("Japanese Envelope #4");
    assert_eq!((chou4.0, chou4.1), (255.12, 581.10));
    assert_eq!(chou4, paper_size("chou #4"));
    // Unknown names keep the old Letter fallback.
    assert_eq!(paper_size("Napkin"), (612.0, 792.0));
}

/// Page Setup's paper reaches the PDF page: the MediaBox is the paper's, A4 is unchanged, B5 is
/// JIS B5, and the Japanese postcard prints at 283.46×419.53 pt. Landscape swaps the sides and
/// fit-to-page keeps the paper size.
#[test]
fn page_setup_paper_sizes_reach_the_pdf_page() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["x"]]})).unwrap();
    let close = |v: &Json, want: f64| (v.as_f64().unwrap() - want).abs() < 0.01;
    for (paper, w, h) in [
        ("A4", 595.28f64, 841.89f64),
        ("B5", 515.91, 728.50),
        ("Japanese Postcard", 283.46, 419.53),
        ("Japanese Double Postcard", 419.53, 566.93),
        ("Japanese Envelope Kaku #2", 680.31, 941.10),
    ] {
        s.execute("pageLayout.pageSetup", json!({"paper": paper, "orientation": "portrait"})).unwrap();
        let pv = s.execute("file.printPreview", json!({})).unwrap();
        let page = &pv["pageList"][0];
        assert_eq!(page["paper"], paper);
        assert!(close(&page["width"], w) && close(&page["height"], h), "{paper}: {page}");
        let (pdf, pages) = pdf_of(&mut s, json!({}));
        assert_eq!(pages, 1);
        let want = format!("/MediaBox [0 0 {w} {h}]");
        assert!(contains(&pdf, &want), "{paper}: wanted {want}");
    }
    // Landscape swaps the sides, and fit-to-page does not change the paper.
    s.execute("pageLayout.pageSetup", json!({"paper": "B5", "orientation": "landscape"})).unwrap();
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 1);
    assert!(contains(&pdf, "/MediaBox [0 0 728.5 515.91]"));
    s.execute("pageLayout.pageSetup", json!({"paper": "B5", "orientation": "portrait"})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({"fitToPage": true}));
    assert!(contains(&pdf, "/MediaBox [0 0 515.91 728.5]"));
    // `pageLayout.size` still takes any name, and an unknown one prints on Letter as before.
    s.execute("pageLayout.size", json!({"paper": "Napkin"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert!(close(&pv["pageList"][0]["width"], 612.0) && close(&pv["pageList"][0]["height"], 792.0));
    // Page Setup refuses an unknown name.
    assert!(s.execute("pageLayout.pageSetup", json!({"paper": "Napkin"})).is_err());
}

/// An empty paper name means no paper is stated; it prints on Letter.
#[test]
fn an_unstated_paper_prints_on_letter() {
    let mut wb = gridcraft_model::Workbook::new();
    std::sync::Arc::make_mut(&mut wb.sheets[0]).set_value(CellRef::new(0, 0), gridcraft_core::Value::Text("x".into()));
    std::sync::Arc::make_mut(&mut wb.sheets[0]).print.paper = String::new();
    let layouts = super::layout::layouts(&wb, &super::layout::PrintOptions::default());
    let l = &layouts[0];
    assert_eq!((l.page_w, l.page_h), (612.0, 792.0));
    assert_eq!(paper_size(""), (612.0, 792.0));
}

/// Both commands that set the paper store a known one under its table name, so every file
/// format finds it.
#[test]
fn paper_size_commands_store_the_table_name() {
    let mut s = s();
    s.execute("pageLayout.size", json!({"paper": "b5-jis"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheets[0].print.paper, "B5");
    s.execute("pageLayout.pageSetup", json!({"paper": "11x17"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheets[0].print.paper, "Tabloid");
    // Statement and the envelopes XLSX names are accepted by both commands (Page Setup refused
    // them before), stored under their table name and printed on their own size.
    s.execute("range.setValues", json!({"range": "A1", "values": [["x"]]})).unwrap();
    let close = |v: &Json, want: f64| (v.as_f64().unwrap() - want).abs() < 0.01;
    for (cmd, given, stored, w, h) in [
        ("pageLayout.pageSetup", "statement", "Statement", 396.0, 612.0),
        ("pageLayout.pageSetup", "envelope #10", "Envelope #10", 297.0, 684.0),
        ("pageLayout.pageSetup", "Envelope-DL", "Envelope DL", 311.81, 623.62),
        ("pageLayout.size", "Statement", "Statement", 396.0, 612.0),
        ("pageLayout.size", "envelope dl", "Envelope DL", 311.81, 623.62),
    ] {
        s.execute(cmd, json!({"paper": given})).unwrap();
        assert_eq!(s.doc().unwrap().wb.sheets[0].print.paper, stored, "{cmd} {given}");
        let pv = s.execute("file.printPreview", json!({})).unwrap();
        let page = &pv["pageList"][0];
        assert!(close(&page["width"], w) && close(&page["height"], h), "{cmd} {given}: {page}");
    }
    // A new workbook still prints on Letter.
    assert_eq!(gridcraft_model::Workbook::new().sheets[0].print.paper, "Letter");
}

#[test]
fn hostile_settings_never_panic_and_cap_pages() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "XFD1048576", "input": "far"})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "near"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"scale": 400, "margins": {"left": 20, "right": 20, "top": 20, "bottom": 20}})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert!(pv["pages"].as_u64().unwrap() <= MAX_PAGES as u64);
    assert_eq!(pv["pages"].as_u64().unwrap(), MAX_PAGES as u64);
    assert_eq!(pv["truncated"], true, "a capped preview must say it is incomplete");
    let one = s.execute("file.printPreview", json!({"page": 1})).unwrap();
    assert_eq!(one["truncated"], true, "a single-page preview must say the same");
    let r = s.execute("file.exportPdf", json!({})).unwrap();
    assert_eq!(r["pages"], MAX_PAGES);
    assert_eq!(r["truncated"], true, "an unbounded export of a capped layout is incomplete");
    let one = s.execute("file.exportPdf", json!({"from": 1, "to": 1})).unwrap();
    assert_eq!((one["pages"].as_u64(), one["truncated"].as_bool()), (Some(1), Some(false)), "the selected one-page output is complete");
    let beyond = s.execute("file.exportPdf", json!({"from": 1, "to": MAX_PAGES as u64 + 1})).unwrap();
    assert_eq!(beyond["truncated"], true, "a request past the capped layout is incomplete");
    let reversed = s.execute("file.exportPdf", json!({"from": MAX_PAGES as u64 + 1, "to": 1})).unwrap();
    assert_eq!(reversed["truncated"], true, "a reversed range reaching past the capped layout is incomplete");
    let pv_one = s.execute("file.printPreview", json!({"from": 1, "to": 1})).unwrap();
    assert_eq!(pv_one["truncated"], false, "a complete selected preview is not flagged as truncated");
    let pv_rev = s.execute("file.printPreview", json!({"from": MAX_PAGES as u64 + 1, "to": 1})).unwrap();
    assert_eq!(pv_rev["truncated"], true, "a reversed preview range reaching past the cap is incomplete");
    // Over, then down stops at the cap as well, along the first row of pages.
    s.execute("pageLayout.pageSetup", json!({"pageOrder": "overThenDown"})).unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!(pv["pages"].as_u64().unwrap(), MAX_PAGES as u64);
    assert_eq!(pv["pageList"][1]["rows"], pv["pageList"][0]["rows"], "the second page is beside the first");
    s.execute("pageLayout.pageSetup", json!({"fitWidth": 1, "fitHeight": 1, "titleRows": "1:1048576", "titleCols": "A:XFD", "headings": true}))
        .unwrap();
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert!(pv["pages"].as_u64().unwrap() <= MAX_PAGES as u64);
    assert!(s.execute("file.exportPdf", json!({"range": "A1:C3"})).is_ok());
    assert!(s.execute("file.exportPdf", json!({"range": "nope"})).is_err());
    assert!(s.execute("file.exportPdf", json!({"sheets": "some"})).is_err());
    // Empty workbook still prints one blank page.
    let mut e = Session::new();
    e.new_workbook();
    let r = e.execute("file.exportPdf", json!({})).unwrap();
    assert_eq!(r["pages"], 1);
    let r = e.execute("file.exportPdf", json!({"sheets": "all"})).unwrap();
    assert_eq!(r["pages"], 1);
    // Weird row sizes and huge fonts.
    s.execute("pageLayout.pageSetup", json!({"fitToPage": false, "scale": 10, "printArea": "A1:B3", "titleRows": "", "titleCols": ""})).unwrap();
    s.execute("home.fontSize", json!({"range": "A1", "size": 409})).unwrap();
    assert!(s.execute("file.exportPdf", json!({})).is_ok());
}

#[test]
fn export_pdf_without_a_path_returns_bytes_and_never_opens_a_dialog() {
    let mut s = s();
    for params in [json!({}), json!({"path": ""}), json!({"path": null})] {
        let r = s.execute("file.exportPdf", params).unwrap();
        assert!(r.get("path").is_none(), "no file is written without a path");
        let bytes = crate::io::base64_decode(r["base64"].as_str().unwrap()).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
    }
    assert!(s.take_ui_requests().is_empty(), "a programmatic call never queues a dialog");
    // Headless callers (CLI, MCP) get the same bytes, not an error.
    assert!(s.execute_headless("file.exportPdf", json!({})).is_ok());
    // With no workbook open it is a clear error, not a panic.
    let mut none = Session::new();
    assert!(none.execute("file.exportPdf", json!({})).is_err());
}

#[test]
fn bands_unit() {
    let b = bands(0, 9, |_| 10.0, |_| 35.0, &[], 100);
    assert_eq!(b, vec![(0, 2), (3, 5), (6, 8), (9, 9)]);
    let b = bands(0, 9, |_| 10.0, |_| 35.0, &[5], 100);
    assert_eq!(b, vec![(0, 2), (3, 4), (5, 7), (8, 9)]);
    // A line larger than the page gets its own band.
    let b = bands(0, 2, |r| if r == 1 { 100.0 } else { 10.0 }, |_| 35.0, &[], 100);
    assert_eq!(b, vec![(0, 0), (1, 1), (2, 2)]);
    assert_eq!(bands(0, 1_000_000, |_| 10.0, |_| 5.0, &[], 3).len(), 3);
    let w = wrap_lines("the quick brown fox jumps", Font::Helvetica, 10.0, 50.0, TextDirection::Auto);
    assert!(w.len() >= 2);
    assert!(w.iter().all(|l| gridcraft_pdf::text_width_with_direction(Font::Helvetica, 10.0, &l.text, l.direction) <= 50.0 || !l.text.contains(' ')));
    let w = wrap_lines("Supercalifragilistic", Font::Helvetica, 10.0, 20.0, TextDirection::Auto);
    assert!(w.len() > 2);
    let long = "abcdefghij".repeat(300);
    let w = wrap_lines(&long, Font::Helvetica, 10.0, 50.0, TextDirection::Auto);
    assert_eq!(w.iter().map(|l| l.text.as_str()).collect::<String>(), long);
    assert!(w.iter().all(|l| gridcraft_pdf::text_width_with_direction(Font::Helvetica, 10.0, &l.text, l.direction) <= 50.0));
    let mut at = 0;
    for l in &w[..w.len() - 1] {
        let one_more = &long[at..at + l.text.len() + 1];
        assert!(gridcraft_pdf::text_width_with_direction(Font::Helvetica, 10.0, one_more, l.direction) > 50.0, "each split is as long as fits");
        at += l.text.len();
    }
}

fn wrapped_text(text: &str, font: Font, size: f32, width: f32) -> Vec<String> {
    wrap_lines(text, font, size, width, TextDirection::Auto).into_iter().map(|line| line.text).collect()
}

#[test]
fn wrapping_ignores_the_width_of_undrawn_bidi_marks() {
    let word = "i\u{200e}".repeat(20);
    assert!(gridcraft_pdf::text_width(Font::Helvetica, 10.0, &word) <= 50.0);
    assert_eq!(wrapped_text(&word, Font::Helvetica, 10.0, 50.0), vec![word.clone()]);
}

/// The wrapper `wrap_lines` replaced, re-measuring strings, as the reference for its lines.
fn wrap_lines_remeasuring(text: &str, font: Font, size: f32, width: f32) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let cand = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if line.is_empty() || gridcraft_pdf::text_width(font, size, &cand) <= width {
                line = cand;
            } else {
                out.push(std::mem::take(&mut line));
                line = word.to_string();
            }
            while gridcraft_pdf::text_width(font, size, &line) > width && line.chars().count() > 1 {
                let chars: Vec<char> = line.chars().collect();
                let (mut lo, mut hi) = (1usize, chars.len());
                while lo < hi {
                    let mid = lo + (hi - lo).div_ceil(2);
                    let cut: String = chars[..mid].iter().collect();
                    if gridcraft_pdf::text_width(font, size, &cut) <= width {
                        lo = mid;
                    } else {
                        hi = mid - 1;
                    }
                }
                if lo == chars.len() {
                    break;
                }
                out.push(chars[..lo].iter().collect());
                line = chars[lo..].iter().collect();
            }
            if out.len() > 2000 {
                return out;
            }
        }
        out.push(line);
    }
    out
}

#[test]
fn wrap_lines_matches_the_remeasuring_wrapper() {
    let texts = [
        "the quick brown fox jumps",
        "Supercalifragilistic",
        "a  b   c\n\nverylongwordthatneedsbreaking short\nend ",
        "Wide WWWWWWWWWW words, iiiiiiii narrow ones; mixed MMMMiiiiMMMM",
        "€ ü ß — unicode Ünïcödé text",
        "",
        " ",
    ];
    for text in texts {
        for font in [Font::Helvetica, Font::HelveticaBold, Font::Courier] {
            for (size, width) in [(10.0, 50.0), (10.0, 20.0), (11.0, 1.0), (8.0, 300.0), (12.0, 0.0)] {
                assert_eq!(
                    wrapped_text(text, font, size, width),
                    wrap_lines_remeasuring(text, font, size, width),
                    "{text:?} {font:?} {size} {width}"
                );
            }
        }
    }
}

#[test]
fn wrapping_a_long_word_in_a_narrow_box_stops_at_the_line_limit() {
    // One character per line: the old wrapper re-measured and copied the rest of the word for
    // each of the 100,000 lines before checking the limit.
    let word = "w".repeat(100_000);
    let lines = wrapped_text(&word, Font::Helvetica, 10.0, 1.0);
    assert!(lines.len() <= 2002, "{}", lines.len());
    assert!(lines.iter().all(|l| l == "w"));
    // A long paragraph in a very wide box is one line.
    let para = vec!["word"; 50_000].join(" ");
    assert_eq!(wrapped_text(&para, Font::Helvetica, 10.0, 1.0e9), vec![para.clone()]);
}

#[test]
fn wrapping_a_long_arabic_word_measures_pieces_not_the_rest_of_the_word() {
    let word = "مرحبا".repeat(10_000);
    if !arabic_face_available() {
        return;
    }
    let lines = wrapped_text(&word, Font::Helvetica, 10.0, 20.0);
    assert!(lines.len() > 2000 && lines.len() <= 2002, "{}", lines.len());
    assert!(lines.iter().take(2000).all(|line| gridcraft_pdf::text_width(Font::Helvetica, 10.0, line) <= 20.0));
    assert!(word.starts_with(&lines.concat()));
}

#[test]
fn center_across_spans_following_empty_center_across_cells() {
    let mut styles = StyleTable::default();
    let across = styles.intern(Style { align: Alignment { h: HAlign::CenterAcross, ..Alignment::default() }, ..Style::default() });
    let mut sh = Sheet::new("S");
    for col in 0..3 {
        sh.set_style(CellRef::new(0, col), across);
    }
    sh.set_value(CellRef::new(0, 0), Value::Text("Title".into()));
    let a1 = CellRef::new(0, 0);
    assert_eq!(center_across_width(&styles, &sh, a1, &[]), sh.col_width(1) + sh.col_width(2));
    sh.set_value(CellRef::new(0, 2), Value::Text("x".into()));
    assert_eq!(center_across_width(&styles, &sh, a1, &[]), sh.col_width(1));
    let merged = [RangeRef::new(CellRef::new(0, 1), CellRef::new(1, 1))];
    assert_eq!(center_across_width(&styles, &sh, a1, &merged), 0.0);
}

#[test]
fn rotated_wrapped_text_prints_rotated() {
    // Upright headers over narrow columns (mark sheets) combine rotation with Wrap Text.
    let mut s = s();
    let header = "Term 1 : Drama : Continuous Assessment";
    s.execute("range.setValues", json!({"range": "A1", "values": [[header, header]]})).unwrap();
    s.execute("home.wrapText", json!({"range": "A1:B1", "on": true})).unwrap();
    s.execute("home.orientation", json!({"range": "A1", "angle": "up"})).unwrap();
    s.execute("home.orientation", json!({"range": "B1", "angle": "down"})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "A:B", "chars": 6})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "1:1", "height": 267})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    let pdf = String::from_utf8_lossy(&pdf);
    // The page holds only these two cells, so every text block on it is a piece of a header.
    let blocks: Vec<&str> = pdf.split("BT\n").skip(1).filter(|b| b.contains(" Tj")).collect();
    let up = blocks.iter().filter(|b| b.contains("\n0 1 -1 0 ")).count();
    let down = blocks.iter().filter(|b| b.contains("\n0 -1 1 0 ")).count();
    // Every piece of both headers is rotated, each wrapped along the row height into a few long lines.
    assert_eq!(up + down, blocks.len(), "a header line printed flat: {blocks:?}");
    assert!((1..=3).contains(&up) && (1..=3).contains(&down), "up {up}, down {down}: {blocks:?}");
}

#[test]
fn checkbox_cells_print_as_boxes_not_true_false() {
    // #2972: a checkbox cell printed its value as TRUE or FALSE.
    let mut s = s();
    s.execute("insert.checkbox", json!({"range": "A1:A2"})).unwrap();
    s.execute("cell.toggleCheckbox", json!({"cell": "A2"})).unwrap();
    s.execute("cell.set", json!({"cell": "C1", "input": "TRUE"})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(!contains(&pdf, "(FALSE) Tj"), "the unchecked box printed as FALSE");
    // Only the plain TRUE in C1 prints as text; the checked box is a filled box.
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("(TRUE) Tj").count(), 1, "the checked box printed as TRUE");
    assert!(contains(&pdf, "0.063 0.486 0.255 rg"), "the checked box is not filled");
    assert!(contains(&pdf, "0.431 0.431 0.431 RG"), "the unchecked box is not outlined");
}

/// #3016's workbook: Sheet1 holds A1:A50 with a page break every 10 rows (5 pages), sheet Two
/// A1:A30 (3 pages), both with the footer "Page &P of &N". Each cell names its sheet, page and
/// row (`S1P2R11`).
fn paged_book() -> Session {
    let mut s = s();
    let labels =
        |sheet: u32, rows: u32| -> Vec<Vec<Json>> { (1..=rows).map(|r| vec![json!(format!("S{sheet}P{}R{r}", (r - 1) / 10 + 1))]).collect() };
    s.execute("range.setValues", json!({"range": "A1", "values": labels(1, 50)})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"rowBreaks": [11, 21, 31, 41], "footer": "&CPage &P of &N"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Two"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1", "values": labels(2, 30)})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"rowBreaks": [11, 21], "footer": "&CPage &P of &N"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s
}

/// Each page of a PDF as (the sheet and page its cells name, its footer): `("S1P2", "Page 2 of
/// 5")`. Pages are the content streams in order (one per page; the workbook has no pictures).
fn printed_pages(pdf: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(pdf);
    let chunks: Vec<&str> = text.split("endstream").collect();
    let streams = chunks.get(..chunks.len().saturating_sub(1)).unwrap_or_default();
    streams
        .iter()
        .map(|page| {
            let shown: Vec<&str> = page.lines().filter_map(|l| l.strip_prefix('(')?.strip_suffix(") Tj")).collect();
            let cells: BTreeSet<&str> = shown.iter().filter(|t| t.starts_with('S')).filter_map(|t| t.split_once('R').map(|(sp, _)| sp)).collect();
            assert_eq!(cells.len(), 1, "a page shows the cells of one printed page: {shown:?}");
            let footer = shown.iter().find(|t| t.starts_with("Page ")).copied().unwrap_or_default();
            (cells.into_iter().next().unwrap_or_default().to_string(), footer.to_string())
        })
        .collect()
}

fn pages_of(s: &mut Session, cmd: &str, p: Json) -> Vec<(String, String)> {
    let r = s.execute(cmd, p.clone()).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"));
    let pdf = crate::io::base64_decode(r["base64"].as_str().unwrap()).unwrap();
    let pages = printed_pages(&pdf);
    assert_eq!(r["pages"].as_u64(), Some(pages.len() as u64), "{cmd} {p}: `pages` counts the printed pages");
    pages
}

#[test]
fn a_page_range_prints_its_pages_under_the_whole_jobs_numbers() {
    // #3016: the cases measured in Excel (ExportAsFixedFormat with From and To).
    let mut s = paged_book();
    let page = |sp: &str, n: u32, of: u32| (sp.to_string(), format!("Page {n} of {of}"));
    let sheet1 = |pages: &[u32]| pages.iter().map(|n| page(&format!("S1P{n}"), *n, 5)).collect::<Vec<_>>();
    for (params, want) in [
        (json!({}), sheet1(&[1, 2, 3, 4, 5])),
        (json!({"from": 2, "to": 3}), sheet1(&[2, 3])),
        (json!({"from": 5, "to": 5}), sheet1(&[5])),
        // `to` past the last page stops at the last page.
        (json!({"from": 4, "to": 99}), sheet1(&[4, 5])),
        // `from` greater than `to` prints the pages between them.
        (json!({"from": 3, "to": 2}), sheet1(&[2, 3])),
        // Only `from`: to the last page; only `to`: from the first.
        (json!({"from": 4}), sheet1(&[4, 5])),
        (json!({"to": 2}), sheet1(&[1, 2])),
        // Whole numbers as text or as 3.0, and `null` or empty text for no bound.
        (json!({"from": "2", "to": 3.0}), sheet1(&[2, 3])),
        (json!({"from": null, "to": ""}), sheet1(&[1, 2, 3, 4, 5])),
        // The whole workbook counts its pages in sheet order: Two's first page is page 6 of 8.
        (json!({"sheets": "all", "from": 5, "to": 6}), vec![page("S1P5", 5, 8), page("S2P1", 6, 8)]),
        (json!({"sheets": "all", "from": 6, "to": 8}), vec![page("S2P1", 6, 8), page("S2P2", 7, 8), page("S2P3", 8, 8)]),
    ] {
        assert_eq!(pages_of(&mut s, "file.exportPdf", params.clone()), want, "file.exportPdf {params}");
        // The printer gets the same pages.
        assert_eq!(pages_of(&mut s, "file.print", params.clone()), want, "file.print {params}");
    }
    // A range that starts after the last page prints nothing: an error, not an empty PDF.
    for cmd in ["file.exportPdf", "file.print", "file.printPreview"] {
        for params in [json!({"from": 6, "to": 7}), json!({"from": 6}), json!({"from": 9, "to": 9, "sheets": "all"})] {
            let e = s.execute(cmd, params.clone()).unwrap_err().to_string();
            assert!(e.contains("nothing to print"), "{cmd} {params}: {e}");
        }
    }
    // A written file holds the same pages.
    let dir = std::env::temp_dir().join(format!("gridcraft-print-range-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("p.pdf");
    let r = s.execute("file.exportPdf", json!({"path": path.to_str().unwrap(), "from": 2, "to": 3})).unwrap();
    assert_eq!(r["pages"], 2);
    assert_eq!(printed_pages(&std::fs::read(&path).unwrap()), sheet1(&[2, 3]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn print_preview_lists_the_pages_of_a_range_under_their_numbers() {
    let mut s = paged_book();
    let pv = s.execute("file.printPreview", json!({"from": 2, "to": 3})).unwrap();
    assert_eq!((pv["pages"].as_u64(), pv["total"].as_u64()), (Some(2), Some(5)));
    let listed: Vec<(u64, &str)> =
        pv["pageList"].as_array().unwrap().iter().map(|p| (p["page"].as_u64().unwrap(), p["rows"].as_str().unwrap())).collect();
    assert_eq!(listed, [(2, "11:20"), (3, "21:30")]);
    let pv = s.execute("file.printPreview", json!({"sheets": "all", "from": 5, "to": 6})).unwrap();
    let listed: Vec<(u64, &str)> =
        pv["pageList"].as_array().unwrap().iter().map(|p| (p["page"].as_u64().unwrap(), p["sheet"].as_str().unwrap())).collect();
    assert_eq!(listed, [(5, "Sheet1"), (6, "Two")]);
    assert_eq!(pv["total"], 8);
    // `page` picks a page by its number in the job; one outside the range is an error.
    assert_eq!(s.execute("file.printPreview", json!({"page": 3, "from": 2, "to": 3})).unwrap()["page"]["rows"], "21:30");
    assert!(s.execute("file.printPreview", json!({"page": 1, "from": 2, "to": 3})).is_err());
    assert!(s.execute("file.printPreview", json!({"page": 6})).is_err());
    // Without a range nothing changes: every page, `pages` and `total` alike.
    let pv = s.execute("file.printPreview", json!({})).unwrap();
    assert_eq!((pv["pages"].as_u64(), pv["total"].as_u64(), pv["pageList"].as_array().map(Vec::len)), (Some(5), Some(5), Some(5)));
}

#[test]
fn a_page_range_counts_the_pages_in_the_sheets_page_order() {
    let mut s = s();
    let rows: Vec<Vec<Json>> = (0..60).map(|r| (0..15).map(|c| json!(r * 100 + c)).collect()).collect();
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"pageOrder": "overThenDown"})).unwrap();
    let pv = s.execute("file.printPreview", json!({"from": 2, "to": 3})).unwrap();
    let listed: Vec<(u64, &str)> =
        pv["pageList"].as_array().unwrap().iter().map(|p| (p["page"].as_u64().unwrap(), p["range"].as_str().unwrap())).collect();
    // Over, then down: page 2 is the top right of the four, page 3 the bottom left.
    assert_eq!(listed, [(2, "K1:O45"), (3, "A46:J60")]);
    assert_eq!(pv["total"], 4);
}

#[test]
fn page_range_params_that_are_not_page_numbers_are_clear_errors() {
    let mut s = paged_book();
    for cmd in ["file.exportPdf", "file.print", "file.printPreview"] {
        for bad_value in [json!(0), json!(-1), json!(2.5), json!("x"), json!("-2"), json!("1.5"), json!(true), json!([2]), json!({"page": 2})] {
            for key in ["from", "to"] {
                let params = json!({ key: bad_value.clone() });
                let e = s.execute(cmd, params.clone()).unwrap_err();
                assert!(matches!(e, crate::EngineError::BadParams { .. }), "{cmd} {params}: {e:?}");
                assert!(e.to_string().contains(&format!("`{key}` must be a page number from 1")), "{cmd} {params}: {e}");
            }
        }
    }
}

#[test]
fn hostile_page_ranges_never_panic() {
    // `every_command_survives_empty_params` for the page range: any value, alone or paired, on
    // every print command gives a result or a clear error, never a caught panic.
    let mut s = paged_book();
    let values = [
        json!(null),
        json!(0),
        json!(1),
        json!(-1),
        json!(2.5),
        json!(1e300),
        json!(-1e300),
        json!(u64::MAX),
        json!(i64::MIN),
        json!(MAX_PAGES + 1),
        json!(""),
        json!(" 3 "),
        json!("x"),
        json!("99999999999999999999999999"),
        json!(true),
        json!([]),
        json!({}),
    ];
    for cmd in ["file.exportPdf", "file.print", "file.printPreview"] {
        for from in &values {
            for to in [json!(null), json!(2), json!(u64::MAX), json!("x")] {
                for params in [json!({"from": from, "to": to}), json!({"to": from}), json!({"from": from, "to": to, "sheets": "all", "page": 7})] {
                    let r = s.execute(cmd, params.clone());
                    assert!(!matches!(r, Err(crate::EngineError::Internal(..))), "{cmd} {params}: {r:?}");
                }
            }
        }
    }
    // Huge numbers are pages after the last one, not an overflow.
    let e = s.execute("file.exportPdf", json!({"from": u64::MAX})).unwrap_err().to_string();
    assert!(e.contains("nothing to print"), "{e}");
    assert_eq!(pages_of(&mut s, "file.exportPdf", json!({"from": 5, "to": u64::MAX})).len(), 1);
    assert_eq!(pages_of(&mut s, "file.exportPdf", json!({"from": 5, "to": 1e300})).len(), 1);
}

#[test]
fn an_equation_without_a_layout_prints_its_source_one_line_per_line() {
    use super::objects::{MAX_FALLBACK_LINES, fallback_lines};
    let mut s = s();
    s.execute("insert.equation", json!({"latex": "x", "cell": "B2"})).unwrap();
    // A file can carry a source the layout engine refuses: two lines here, in a frame 100 px
    // (75 pt) tall, which holds six 12 pt lines.
    let with_source = |text: &str| {
        let mut wb = (*s.doc().unwrap().wb).clone();
        if let Some(sh) = wb.sheet_mut(0) {
            for x in sh.shapes.iter_mut() {
                x.text = text.into();
                x.anchor.height = 100.0;
            }
        }
        let mut t = Session::new();
        t.add_document(crate::DocState::new(wb, None, "Book".into(), crate::Trust::FromFile));
        pdf_of(&mut t, json!({})).0
    };
    let pdf = with_source("frac{\nsecond line");
    assert!(contains(&pdf, "(frac{) Tj"), "the first line is its own text run");
    assert!(contains(&pdf, "(second line) Tj"), "and so is the second");
    assert!(!contains(&pdf, "(frac{?second line) Tj"), "the newline is not printed as ?");
    let (y1, y2) = (text_y(&pdf, "frac{").unwrap(), text_y(&pdf, "second line").unwrap());
    assert!(y1 > y2 && y1 - y2 < 13.0, "the second line sits one line below the first: {y1} {y2}");
    // Lines the frame cannot hold are not printed.
    let pdf = with_source(&"l\n".repeat(10_000));
    assert_eq!(String::from_utf8_lossy(&pdf).matches("(l) Tj").count(), 6);
    // Whatever the frame, the count is capped; a frame too low for one line still shows the first.
    let tall = "l\n".repeat(10_000);
    assert_eq!(fallback_lines(&tall, f32::INFINITY, 12.0).count(), MAX_FALLBACK_LINES);
    assert_eq!(fallback_lines(&tall, 1.0e9, 12.0).count(), MAX_FALLBACK_LINES);
    assert_eq!(fallback_lines("a\nb\nc", 30.0, 12.0).count(), 2);
    assert_eq!(fallback_lines("a\nb", 0.0, 12.0).count(), 1);
    assert_eq!(fallback_lines("a\nb", f32::NAN, 12.0).count(), 1);
}

#[test]
fn the_fallback_text_is_clipped_to_the_equation_frame() {
    // A long line of a source that does not lay out, in a narrow frame (40 by 100 px, 30 by
    // 75 pt): the lines are drawn inside a clip of the frame, nested in the block's, so they
    // cannot run over neighbours, and the clip is lifted again before the next object (a text
    // box below the equation in the same block) is drawn.
    let mut s = s();
    s.execute("insert.equation", json!({"latex": "x", "cell": "B2"})).unwrap();
    s.execute("insert.textBox", json!({"at": "B12", "text": "later box"})).unwrap();
    let mut wb = (*s.doc().unwrap().wb).clone();
    if let Some(sh) = wb.sheet_mut(0) {
        for x in sh.shapes.iter_mut().filter(|x| x.kind == gridcraft_model::ShapeKind::Equation) {
            x.text = format!("frac{{{}", "l".repeat(200));
            x.anchor.width = 40.0;
            x.anchor.height = 100.0;
        }
    }
    let mut t = Session::new();
    t.add_document(crate::DocState::new(wb, None, "Book".into(), crate::Trust::FromFile));
    let (pdf, _) = pdf_of(&mut t, json!({}));
    let text = String::from_utf8_lossy(&pdf);
    let clip = text.find("30 75 re W n").expect("a clip the size of the frame");
    let run = text.find("(frac{llll").expect("the source line");
    let later = text.find("(later box) Tj").expect("the text box after the equation");
    assert!(clip < run && run < later, "clip, then the text, then the later object");
    // The net number of saved graphics states (`q` less `Q`) before an operator.
    let depth = |at: usize| text[..at].lines().filter(|l| *l == "q").count() as i64 - text[..at].lines().filter(|l| *l == "Q").count() as i64;
    assert_eq!(depth(run), depth(clip), "the text is drawn under the frame's clip");
    assert_eq!(depth(later), depth(clip) - 1, "the later object is drawn with the frame's state restored");
}

#[test]
#[allow(clippy::disallowed_methods)] // tests run only off wasm, where the clock exists
fn an_equation_source_of_a_megabyte_prints_a_bounded_excerpt() {
    // A file can carry a source far past `MAX_SOURCE_BYTES` (the drawing part may be 512 MiB). It
    // never lays out, so the fallback prints the first 4,096 bytes and does no work on the rest:
    // the PDF holds one run of that length, not the megabyte, and export takes bounded time.
    let mut s = s();
    s.execute("insert.equation", json!({"latex": "x", "cell": "B2"})).unwrap();
    let mut wb = (*s.doc().unwrap().wb).clone();
    if let Some(sh) = wb.sheet_mut(0) {
        for x in sh.shapes.iter_mut() {
            x.text = "l".repeat(1 << 20);
        }
    }
    let mut t = Session::new();
    t.add_document(crate::DocState::new(wb, None, "Book".into(), crate::Trust::FromFile));
    let start = std::time::Instant::now();
    let (pdf, _) = pdf_of(&mut t, json!({}));
    let took = start.elapsed();
    let text = String::from_utf8_lossy(&pdf);
    let longest = text.split(|c| c != 'l').map(str::len).max().unwrap_or(0);
    assert_eq!(longest, gridcraft_math::MAX_SOURCE_BYTES, "the run is the excerpt and no more");
    assert!(pdf.len() < 64 * 1024, "the PDF holds the excerpt, not the megabyte: {} bytes", pdf.len());
    assert!(took < std::time::Duration::from_secs(5), "{took:?}");
}

#[test]
fn equations_print_with_the_symbol_font() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    s.execute("insert.equation", json!({"latex": "\\sum_{i=1}^{n} \\alpha_i \\le \\infty \\pm \\sqrt{x} \\times \\partial y", "cell": "B2"}))
        .unwrap();
    s.execute("insert.equation", json!({"latex": "\\mathbb{R} \\oplus \\text{\u{4E2D}}", "cell": "B8"})).unwrap();
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert!(contains(&pdf, "/BaseFont /Symbol >>"), "maths symbols use the Symbol font");
    assert!(contains(&pdf, "/BaseFont /Times-Italic"), "variables are italic");
    // The summation (0xE5) and alpha (0x61) codes in Symbol.
    assert!(contains(&pdf, "(\\345) Tj") && contains(&pdf, "(a) Tj"));
    // A glyph no standard font has is a [?] box.
    assert!(contains(&pdf, "(?) Tj"));
}

/// Printing the workbook leaves out sheets marked not to print, unless every sheet is.
#[test]
fn workbook_printing_skips_excluded_sheets() {
    use gridcraft_core::Value;
    let mut wb = gridcraft_model::Workbook::new();
    wb.sheets.clear();
    for name in ["One", "Two"] {
        let mut sh = gridcraft_model::Sheet::new(name);
        sh.set_value(CellRef::new(0, 0), Value::Text(name.into()));
        wb.sheets.push(std::sync::Arc::new(sh));
    }
    let all = super::layout::PrintOptions { all_sheets: true, ..Default::default() };
    let printed = |wb: &gridcraft_model::Workbook| super::layout::layouts(wb, &all).iter().map(|l| l.sheet).collect::<Vec<_>>();
    assert_eq!(printed(&wb), vec![0, 1]);
    std::sync::Arc::make_mut(&mut wb.sheets[0]).print.excluded = true;
    assert_eq!(printed(&wb), vec![1]);
    // Printing the active sheet alone still prints it.
    let active = super::layout::PrintOptions::default();
    assert_eq!(super::layout::layouts(&wb, &active).iter().map(|l| l.sheet).collect::<Vec<_>>(), vec![0]);
    std::sync::Arc::make_mut(&mut wb.sheets[1]).print.excluded = true;
    assert_eq!(printed(&wb), vec![0, 1]);
}

/// Page Setup's `excluded` marks the sheet; whole-workbook PDF export then skips it.
#[test]
fn page_setup_excluded_leaves_the_sheet_out_of_workbook_export() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "one"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "two"})).unwrap();
    let (_, both) = pdf_of(&mut s, json!({"sheets": "all"}));
    assert_eq!(both, 2);
    assert!(s.execute("pageLayout.pageSetup", json!({})).unwrap().get("excluded").is_none());
    let r = s.execute("pageLayout.pageSetup", json!({"sheet": "Two", "excluded": true})).unwrap();
    assert_eq!(r["excluded"], true);
    let (pdf, one) = pdf_of(&mut s, json!({"sheets": "all"}));
    assert_eq!(one, 1);
    assert!(contains(&pdf, "(one) Tj") && !contains(&pdf, "(two) Tj"));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(pdf_of(&mut s, json!({"sheets": "all"})).1, 2);
}

/// Workbook printing never falls back to an excluded sheet when every other sheet is empty, and a
/// range given for an excluded active sheet still prints.
#[test]
fn excluded_active_sheet_is_not_the_empty_fallback_but_prints_an_explicit_range() {
    use gridcraft_core::Value;
    let mut wb = gridcraft_model::Workbook::new();
    wb.sheets.clear();
    let mut one = gridcraft_model::Sheet::new("One");
    one.set_value(CellRef::new(0, 0), Value::Text("One".into()));
    one.print.excluded = true;
    wb.sheets.push(std::sync::Arc::new(one));
    wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Two")));
    assert_eq!(wb.active_sheet(), 0);
    let sheets_of = |opts: &super::layout::PrintOptions| super::layout::layouts(&wb, opts).iter().map(|l| l.sheet).collect::<Vec<_>>();
    // One is excluded, Two is blank: Two's blank page, not One.
    let all = super::layout::PrintOptions { all_sheets: true, ..Default::default() };
    assert_eq!(sheets_of(&all), vec![1]);
    // An explicit range for the (excluded) active sheet prints it.
    let ranged = super::layout::PrintOptions {
        all_sheets: true,
        ranges: gridcraft_core::RangeRef::parse("A1:B2").into_iter().collect(),
        ..Default::default()
    };
    let lays = super::layout::layouts(&wb, &ranged);
    assert_eq!(lays.iter().map(|l| (l.sheet, l.area)).collect::<Vec<_>>(), vec![(0, gridcraft_core::RangeRef::parse("A1:B2").unwrap())]);
}

/// When every visible sheet is excluded they all print, with or without a range for the active one.
#[test]
fn every_sheet_excluded_prints_them_all_also_with_a_range() {
    use gridcraft_core::Value;
    let mut wb = gridcraft_model::Workbook::new();
    wb.sheets.clear();
    for name in ["One", "Two"] {
        let mut sh = gridcraft_model::Sheet::new(name);
        sh.set_value(CellRef::new(0, 0), Value::Text(name.into()));
        sh.print.excluded = true;
        wb.sheets.push(std::sync::Arc::new(sh));
    }
    let sheets_of = |opts: &super::layout::PrintOptions| super::layout::layouts(&wb, opts).iter().map(|l| l.sheet).collect::<Vec<_>>();
    assert_eq!(sheets_of(&super::layout::PrintOptions { all_sheets: true, ..Default::default() }), vec![0, 1]);
    let ranged = super::layout::PrintOptions {
        all_sheets: true,
        ranges: gridcraft_core::RangeRef::parse("A1:B2").into_iter().collect(),
        ..Default::default()
    };
    assert_eq!(sheets_of(&ranged), vec![0, 1]);
}

#[test]
fn chart_budget_counts_path_points_and_drops_charts_that_do_not_fit() {
    use gridcraft_chart::Prim;
    let line = |n: usize| Prim::Line { pts: vec![[0.0, 0.0]; n], color: [0, 0, 0, 255], width: 1.0, dash: false };
    // A smoothed line is its points, not one unit.
    assert_eq!(chart_cost(&[line(4000), Prim::Circle { cx: 0.0, cy: 0.0, r: 1.0, fill: None, stroke: None }]), 4002);
    // Room for exactly two copies of a 1,000-point chart.
    let mut pics = PicCache::default();
    pics.chart_prims = MAX_CHART_PRIMS - 2002;
    let mut renders = 0;
    for expect in [true, true, false, false] {
        let got = pics.chart((0, 0), || {
            renders += 1;
            vec![line(1000)]
        });
        assert_eq!(got.is_some(), expect);
    }
    assert_eq!(renders, 1, "a rejected chart is not rendered again");
    assert!(pics.charts.is_empty(), "and its primitives are not kept");
    // A chart too big for what is left is dropped without being cached at all.
    let mut pics = PicCache::default();
    pics.chart_prims = MAX_CHART_PRIMS - 10;
    assert!(pics.chart((0, 1), || vec![line(1000)]).is_none());
    assert!(pics.charts.is_empty() && pics.rejected_charts.contains(&(0, 1)));
}

/// Saving as .xlsx, which can't hold the `excluded` mark, says so in the result; the format that
/// keeps it, a plain copy, and a workbook without the mark save quietly.
#[test]
fn saving_reports_an_excluded_mark_the_format_drops() {
    let dir = std::env::temp_dir().join(format!("gridcraft-save-losses-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let excluded = |path: &str| {
        let mut s = Session::new();
        s.execute("file.open", json!({"path": path})).unwrap();
        s.doc().unwrap().wb.sheets.iter().any(|sh| sh.print.excluded)
    };
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "one"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
    for r in [s.execute("file.saveAs", json!({"path": at("plain.xlsx")})), s.execute("file.save", json!({})), s.execute("file.saveBytes", json!({}))]
    {
        assert!(r.unwrap().get("warnings").is_none(), "nothing is lost");
    }
    s.execute("pageLayout.pageSetup", json!({"sheet": "Two", "excluded": true})).unwrap();
    let saved = s.execute("file.save", json!({})).unwrap();
    assert!(saved["warnings"][0].as_str().is_some_and(|w| w.contains("Two")), "{saved}");
    assert!(!excluded(&at("plain.xlsx")), "the mark is gone once the file is reopened");
    for r in [
        s.execute("file.saveAs", json!({"path": at("marked.xlsm")})),
        s.execute("file.saveBytes", json!({"format": "xlsx"})),
        s.execute_headless("file.save", json!({"path": at("headless.xlsx")})),
    ] {
        assert!(r.unwrap()["warnings"][0].as_str().is_some_and(|w| w.contains("Two")));
    }
    assert!(s.take_ui_requests().is_empty(), "a programmatic save never asks");
    assert!(s.execute("file.saveAs", json!({"path": at("copy.csv")})).unwrap().get("warnings").is_none());
    assert!(s.execute("file.saveAs", json!({"path": at("kept.json")})).unwrap().get("warnings").is_none());
    assert!(excluded(&at("kept.json")), "GridCraft's own format keeps it");
    let _ = std::fs::remove_dir_all(&dir);
}

fn preview_ranges(s: &mut Session, p: Json) -> Vec<String> {
    let r = s.execute("file.printPreview", p).unwrap();
    r["pageList"].as_array().unwrap().iter().map(|pg| pg["range"].as_str().unwrap().to_string()).collect()
}

#[test]
fn a_range_prints_instead_of_the_print_area_and_each_area_gets_its_own_pages() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
    s.execute("cell.set", json!({"cell": "H20", "input": "y"})).unwrap();
    s.execute("pageLayout.pageSetup", json!({"printArea": "F10:H20"})).unwrap();
    assert_eq!(preview_ranges(&mut s, json!({})), ["F10:H20"]);
    assert_eq!(preview_ranges(&mut s, json!({"range": "A1:B2"})), ["A1:B2"]);
    // Several areas, like a multi-area selection: one run of pages each, in the order given.
    assert_eq!(preview_ranges(&mut s, json!({"range": "D4:E5,A1:B2"})), ["D4:E5", "A1:B2"]);
    let second_area = json!({"range": "D4:E5,A1:B2", "from": 2, "to": 2});
    let preview = s.execute("file.printPreview", second_area.clone()).unwrap();
    assert_eq!(preview["pageList"].as_array().unwrap().len(), 1);
    assert_eq!(preview["pageList"][0]["range"], "A1:B2");
    assert_eq!(preview["pageList"][0]["page"], 2);
    let (pdf, count) = pdf_of(&mut s, second_area);
    assert_eq!(count, 1);
    assert!(contains(&pdf, "/Count 1 >>"));
    assert!(contains(&pdf, "(x) Tj"));
    assert_eq!(preview_ranges(&mut s, json!({"range": "Sheet1!A1:B2, D4:E5"})), ["A1:B2", "D4:E5"]);
    let (_, pages) = pdf_of(&mut s, json!({"range": "A1:B2,D4:E5"}));
    assert_eq!(pages, 2);
    for bad in ["A1:B2,", "A1:B2,nope", ","] {
        assert!(s.execute("file.printPreview", json!({"range": bad})).is_err(), "{bad}");
    }
}

#[test]
fn a_sheet_qualifier_on_a_later_area_does_not_swallow_the_earlier_ones() {
    let mut s = s();
    assert_eq!(preview_ranges(&mut s, json!({"range": "A1:B2,Sheet1!D4:E5"})), ["A1:B2", "D4:E5"]);
    assert_eq!(preview_ranges(&mut s, json!({"range": "Sheet1!A1:B2,Sheet1!D4:E5"})), ["A1:B2", "D4:E5"]);
    // A comma inside a quoted sheet name is not an area separator.
    assert_eq!(preview_ranges(&mut s, json!({"range": "A1:B2,'a,b'!D4:E5"})), ["A1:B2", "D4:E5"]);
}

fn xlsx_with_paper_id(id: u16) -> Vec<u8> {
    use std::io::{Cursor, Read, Write};
    let mut wb = gridcraft_model::Workbook::new();
    wb.sheet_mut(0).unwrap().set_value(CellRef::new(0, 0), gridcraft_core::Value::Text("x".into()));
    wb.sheet_mut(0).unwrap().print.paper = "Legal".into();
    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();
    let mut input = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..input.len() {
        let mut part = input.by_index(i).unwrap();
        let mut data = Vec::new();
        part.read_to_end(&mut data).unwrap();
        let name = part.name().unwrap().to_string();
        if name == "xl/worksheets/sheet1.xml" {
            let xml = String::from_utf8(data).unwrap();
            assert!(xml.contains(r#"paperSize="5""#));
            // Set the input id independently of the shared paper-name mapping under test.
            data = xml.replace(r#"paperSize="5""#, &format!(r#"paperSize="{id}""#)).into_bytes();
        }
        output.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        output.write_all(&data).unwrap();
    }
    output.finish().unwrap().into_inner()
}

fn check_imported_paper(id: u16, paper: &str, width: f64, height: f64) {
    let bytes = xlsx_with_paper_id(id);
    let mut s = Session::new();
    s.execute("file.open", json!({"name": "paper.xlsx", "base64": crate::io::base64_encode(&bytes)})).unwrap();
    assert_eq!(s.execute("pageLayout.pageSetup", json!({})).unwrap()["paper"], paper);
    let preview = s.execute("file.printPreview", json!({})).unwrap();
    let page = &preview["pageList"][0];
    assert!((page["width"].as_f64().unwrap() - width).abs() < 0.01, "{page}");
    assert!((page["height"].as_f64().unwrap() - height).abs() < 0.01, "{page}");
    let (pdf, pages) = pdf_of(&mut s, json!({}));
    assert_eq!(pages, 1);
    assert!(contains(&pdf, &format!("/MediaBox [0 0 {width} {height}]")), "paper id {id}");
}

/// XLSX id 34 is ISO B5 (176 x 250 mm), not the Letter fallback of the old name.
#[test]
fn imported_xlsx_b5_envelope_uses_iso_b5_print_dimensions() {
    check_imported_paper(34, "B5 (ISO)", 498.90, 708.66);
}

#[test]
fn imported_statement_and_envelopes_print_at_their_xlsx_paper_sizes() {
    check_imported_paper(6, "Statement", 396.0, 612.0);
    check_imported_paper(20, "Envelope #10", 297.0, 684.0);
    check_imported_paper(27, "Envelope DL", 311.81, 623.62);
    check_imported_paper(999, "Letter", 612.0, 792.0);
}

#[test]
fn paper_command_help_lists_the_model_catalog() {
    let commands = s().commands();
    let papers = gridcraft_model::paper::PAPERS.map(|(name, _, _)| name);
    for (id, prefix) in [("pageLayout.size", "paper: "), ("pageLayout.pageSetup", "paper?: ")] {
        let params = commands.iter().find(|command| command.id == id).unwrap().params;
        let (_, options) = params.split_once(prefix).unwrap();
        let (choices, _) = options.split_once(" (B4/B5/B6 are the JIS sizes)").unwrap();
        assert!(choices.split('|').eq(papers), "{id}: {params}");
    }
}

#[test]
fn printed_cells_are_formatted_once_with_the_same_text() {
    // A non-General cell was formatted for its colour and again for its text.
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1.5, 45000, "text", 7, -2, 12]]})).unwrap();
    let codes = ["0.00", "m/d/yyyy", "@", "0.0 \"kg\"", "[Red]0.0;[Blue]-0.0", "0*-"];
    for (col, code) in ["A1", "B1", "C1", "D1", "E1", "F1"].iter().zip(codes) {
        s.execute("home.numberFormat", json!({"range": col, "code": code})).unwrap();
    }
    super::text::FORMAT_CALLS.with(|n| n.set(0));
    let (pdf, _) = pdf_of(&mut s, json!({}));
    assert_eq!(super::text::FORMAT_CALLS.with(std::cell::Cell::get), codes.len());
    let wb = &s.doc().unwrap().wb;
    for (col, code) in codes.iter().enumerate() {
        let v = wb.active().unwrap().value(CellRef::new(0, col as u32));
        let shown = crate::display::value_text_as(wb, &v, code);
        assert!(contains(&pdf, &format!("({shown}) Tj")), "{code} prints as {shown}");
    }
}

#[test]
fn hollow_wordart_without_a_card_leaves_the_cell_visible() {
    use gridcraft_model::{Anchor, Color, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let mut s = s();
    s.execute("home.fillColor", json!({"range": "A1:D6", "color": "#336699"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().shapes.push(Shape {
            id: 1,
            kind: ShapeKind::WordArt,
            anchor: Anchor { cell: gridcraft_core::CellRef::new(1, 1), width: 120.0, height: 40.0, ..Anchor::default() },
            fill: Color::Auto,
            line: Color::Auto,
            text: "HOLLOW".into(),
            format: ShapeFormat {
                text_outline: Some((Color::Rgb(0x000000), 1.5)),
                three_d: Some(Shape3d { format: Sp3d { extrusion_height: Some(4.0), ..Sp3d::default() }, scene: None }),
                // An explicit text-box frame, not the card an omitted flag gives a WordArt.
                tx_box: Some(true),
                ..ShapeFormat::default()
            },
            rotation: 0.0,
            math: Default::default(),
        });
    }
    let page = pdf_pages(&mut s).remove(0);
    assert!(contains(page.as_bytes(), "HOLLOW"), "the WordArt still prints: {page}");
    assert!(!contains(page.as_bytes(), "1 1 1 rg"), "a hollow front with no card keeps the cell visible: {page}");
    assert!(!contains(page.as_bytes(), "0.784 0.784 0.784 rg"), "no default gray card face is painted: {page}");
    assert!(!page.contains(" h f"), "no card polygon is painted: {page}");
}

/// A near-limit page reserves visible shape geometry as well as required text: an empty Ellipse's
/// polygon must not spend the room a later required text run needs, so the decorative extrusion
/// stops earlier. With plentiful room the extrusion still draws in full.
#[test]
fn near_limit_page_reserves_shape_geometry_before_text_extrusion() {
    use gridcraft_model::{Anchor, Color, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let wordart = Shape {
        id: 1,
        kind: ShapeKind::WordArt,
        anchor: Anchor { cell: CellRef::new(2, 1), width: 60.0, height: 20.0, ..Anchor::default() },
        fill: Color::Auto,
        line: Color::Auto,
        text: "W".into(),
        format: ShapeFormat {
            three_d: Some(Shape3d { format: Sp3d { extrusion_height: Some(60.0), ..Sp3d::default() }, scene: None }),
            tx_box: Some(true),
            ..ShapeFormat::default()
        },
        rotation: 0.0,
        math: Default::default(),
    };
    let ellipse = Shape {
        id: 2,
        kind: ShapeKind::Ellipse,
        anchor: Anchor { cell: CellRef::new(2, 3), width: 40.0, height: 20.0, ..Anchor::default() },
        fill: Color::Rgb(0x336699),
        line: Color::Auto,
        text: String::new(),
        format: ShapeFormat::default(),
        rotation: 0.0,
        math: Default::default(),
    };
    let required_text = Shape {
        id: 3,
        kind: ShapeKind::TextBox,
        anchor: Anchor { cell: CellRef::new(2, 5), width: 60.0, height: 20.0, ..Anchor::default() },
        fill: Color::Auto,
        line: Color::Auto,
        text: "KEEP".into(),
        format: ShapeFormat::default(),
        rotation: 0.0,
        math: Default::default(),
    };
    let run = |with_ellipse: bool, room: Option<usize>| -> Vec<u8> {
        let mut wb = Workbook::new();
        {
            let sh = wb.sheet_mut(0).unwrap();
            sh.shapes.push(wordart.clone());
            if with_ellipse {
                sh.shapes.push(ellipse.clone());
            }
            sh.shapes.push(required_text.clone());
        }
        let lay = super::layout::layout_sheet(&wb, 0, &PrintOptions::default(), Some(RangeRef::parse("A1:H12").unwrap())).unwrap();
        let sh = wb.sheet(0).unwrap();
        let k = lay.k();
        let shape_bounds: Vec<_> = sh
            .shapes
            .iter()
            .map(|shp| super::objects::painted_bounds(shp, super::objects::anchor_rect(sh, &shp.anchor), lay.scale, k, sh.right_to_left))
            .collect();
        let b = super::draw::make_block(&wb, 0, sh, (0, 11), (0, 7), (40.0, 40.0), &lay);
        let mut doc = PdfDoc::new();
        let pg = doc.add_page(lay.page_w, lay.page_h);
        if let Some(room) = room {
            // Leave `room` bytes below the 64 MiB content limit, as earlier output on a near-limit
            // page would.
            let chunk = "x".repeat(1024 * 1024);
            while pg.content_room() > room + 2 * chunk.len() {
                pg.text(0.0, 10.0, 8.0, Font::Helvetica, [0, 0, 0], &chunk);
            }
            let tail = pg.content_room().saturating_sub(room);
            if tail > 1024 {
                pg.text(0.0, 10.0, 8.0, Font::Helvetica, [0, 0, 0], &"x".repeat(tail - 1024));
            }
        }
        let mut pics = super::objects::PicCache::default();
        super::objects::draw_objects(
            pg,
            super::objects::ObjectPass { wb: &wb, si: 0, sh, b: &b, pics: &mut pics, hf_room: 0, shape_bounds: &shape_bounds },
        );
        doc.finish().expect("a near-limit page keeps room for its required text")
    };
    let wordart_runs = |pdf: &[u8]| String::from_utf8_lossy(pdf).matches("(W) Tj").count();
    let has_keep = |pdf: &[u8]| String::from_utf8_lossy(pdf).contains("(KEEP) Tj");
    // 4,000 bytes free: three extrusion steps without the Ellipse, none once its 72-point
    // polygon is reserved.
    let without = run(false, Some(4_000));
    let without_runs = wordart_runs(&without);
    drop(without);
    let with = run(true, Some(4_000));
    let with_runs = wordart_runs(&with);
    assert!(has_keep(&with), "the required text after the Ellipse still prints");
    assert!(with_runs < without_runs, "the Ellipse's reserved geometry stops the extrusion earlier: with={with_runs} without={without_runs}");
    drop(with);
    // Plentiful room: the full 24 extrusion copies plus the front and outline run.
    let full = run(true, None);
    assert_eq!(wordart_runs(&full), 26, "a plentiful page draws the full extrusion");
    assert!(has_keep(&full), "the required text prints on a plentiful page");
}

#[test]
fn a_wordart_without_a_tx_box_flag_gets_its_card_face() {
    use gridcraft_model::{Anchor, Color, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let mut s = s();
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().shapes.push(Shape {
            id: 1,
            kind: ShapeKind::WordArt,
            anchor: Anchor { cell: gridcraft_core::CellRef::new(1, 1), width: 120.0, height: 40.0, ..Anchor::default() },
            fill: Color::Auto,
            line: Color::Auto,
            text: "CARD".into(),
            format: ShapeFormat {
                text_outline: Some((Color::Rgb(0x000000), 1.5)),
                three_d: Some(Shape3d { format: Sp3d { extrusion_height: Some(4.0), ..Sp3d::default() }, scene: None }),
                ..ShapeFormat::default()
            },
            rotation: 0.0,
            math: Default::default(),
        });
    }
    let page = pdf_pages(&mut s).remove(0);
    assert!(contains(page.as_bytes(), "CARD"), "the WordArt still prints: {page}");
    assert!(contains(page.as_bytes(), "0.784 0.784 0.784 rg"), "the card face paints behind the letters: {page}");
    assert!(page.contains(" m ") && page.contains(" h f"), "the card polygon itself is painted: {page}");
}

#[test]
fn an_imported_huge_extrusion_depth_is_capped_for_pagination() {
    use gridcraft_model::{Anchor, Color, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let mut wb = Workbook::new();
    {
        let sh = wb.sheet_mut(0).unwrap();
        sh.set_value(CellRef::new(1, 1), gridcraft_core::Value::Number(1.0));
        sh.shapes.push(Shape {
            id: 1,
            kind: ShapeKind::WordArt,
            anchor: Anchor { cell: CellRef::new(1, 1), width: 60.0, height: 20.0, ..Anchor::default() },
            fill: Color::Rgb(0x336699),
            line: Color::Auto,
            text: "D".into(),
            format: ShapeFormat {
                three_d: Some(Shape3d { format: Sp3d { extrusion_height: Some(100_000.0), ..Sp3d::default() }, scene: None }),
                ..ShapeFormat::default()
            },
            rotation: 0.0,
            math: Default::default(),
        });
    }
    let r = super::layout::print_range(wb.sheet(0).unwrap()).unwrap();
    assert!(r.end.row < 200, "an extreme imported depth is capped at the 1584 pt edit range: {r:?}");
}

#[test]
fn a_rotated_flat_face_paginates_its_shape_rotation_not_the_camera() {
    use gridcraft_model::{Anchor, Camera3d, Color, Rotation3d, Scene3d, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let mut wb = Workbook::new();
    {
        let sh = wb.sheet_mut(0).unwrap();
        sh.set_value(CellRef::new(2, 1), gridcraft_core::Value::Number(1.0));
        sh.shapes.push(Shape {
            id: 1,
            kind: ShapeKind::Rectangle,
            anchor: Anchor { cell: CellRef::new(2, 1), width: 1000.0, height: 20.0, ..Anchor::default() },
            fill: Color::Rgb(0x336699),
            line: Color::Auto,
            text: String::new(),
            format: ShapeFormat {
                three_d: Some(Shape3d {
                    format: Sp3d::default(),
                    scene: Some(Scene3d {
                        camera: Camera3d { rotation: Some(Rotation3d { x: 0.0, y: 0.0, z: 90.0 }), ..Camera3d::default() },
                        ..Scene3d::default()
                    }),
                }),
                ..ShapeFormat::default()
            },
            rotation: 90.0,
            math: Default::default(),
        });
    }
    let r = super::layout::print_range(wb.sheet(0).unwrap()).unwrap();
    assert!(r.end.row - r.start.row > 20, "the flat face paints its 1000 px width vertically: {r:?}");
}

#[test]
fn right_to_left_paginates_a_rotated_unwrapped_text_box_above_its_anchor() {
    use gridcraft_model::{Anchor, Camera3d, Color, Rotation3d, Scene3d, Shape, Shape3d, ShapeFormat, ShapeKind, ShapeTextAlign, Sp3d};
    let start_row = |rotation: f32| {
        let mut wb = Workbook::new();
        {
            let sh = wb.sheet_mut(0).unwrap();
            sh.right_to_left = true;
            sh.set_value(CellRef::new(10, 1), gridcraft_core::Value::Number(1.0));
            sh.shapes.push(Shape {
                id: 1,
                kind: ShapeKind::WordArt,
                anchor: Anchor { cell: CellRef::new(10, 1), dx: 36.0, dy: 0.0, width: 40.0, height: 20.0, ..Anchor::default() },
                fill: Color::Auto,
                line: Color::Auto,
                text: "A".repeat(30),
                format: ShapeFormat {
                    align: Some(ShapeTextAlign::Right),
                    no_wrap: true,
                    tx_box: Some(true),
                    // Three-D is what puts a text box's overflow into the paginated extent.
                    three_d: Some(Shape3d {
                        format: Sp3d::default(),
                        scene: Some(Scene3d {
                            camera: Camera3d { rotation: Some(Rotation3d::default()), ..Camera3d::default() },
                            ..Scene3d::default()
                        }),
                    }),
                    ..ShapeFormat::default()
                },
                rotation,
                math: Default::default(),
            });
        }
        super::layout::print_range(wb.sheet(0).unwrap()).unwrap().start.row
    };
    // The used cell keeps the unrotated range at its own row; the mirrored 90° text paints above it.
    assert_eq!(start_row(0.0), 10, "no rotation keeps the anchor's row");
    assert!(start_row(90.0) < 8, "the mirrored rotation paints above the anchor row: {}", start_row(90.0));
}

/// A card at zero depth with a rotated camera still has to sit under its front text.
fn zero_depth_page(rotation: Option<f32>) -> String {
    use gridcraft_model::{Anchor, Camera3d, Color, Rotation3d, Scene3d, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
    let mut s = s();
    s.execute("pageLayout.pageSetup", json!({"printArea": "A1:F8"})).unwrap();
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().shapes.push(Shape {
            id: 1,
            kind: ShapeKind::WordArt,
            anchor: Anchor { cell: gridcraft_core::CellRef::new(1, 1), width: 120.0, height: 40.0, ..Anchor::default() },
            fill: Color::Rgb(0xC8C8C8),
            line: Color::Auto,
            text: "D".into(),
            format: ShapeFormat {
                three_d: Some(Shape3d {
                    format: Sp3d { extrusion_height: Some(0.0), ..Sp3d::default() },
                    scene: Some(Scene3d {
                        camera: Camera3d {
                            preset: "orthographicFront".into(),
                            rotation: rotation.map(|z| Rotation3d { x: 0.0, y: 0.0, z }),
                            ..Camera3d::default()
                        },
                        ..Scene3d::default()
                    }),
                }),
                ..ShapeFormat::default()
            },
            rotation: 0.0,
            math: Default::default(),
        });
    }
    pdf_pages(&mut s).remove(0)
}

#[test]
fn zero_depth_wordart_draws_the_projected_card_face() {
    let flat = zero_depth_page(None);
    let turned = zero_depth_page(Some(30.0));
    let fills = |page: &str| page.matches(" f\n").count();
    assert_eq!(fills(&turned), fills(&flat), "the projected face replaces the flat one:\n{turned}");
}

#[test]
fn text_no_font_can_draw_still_exports_and_warns_the_caller() {
    // U+0A84 is an unassigned Gujarati code point: no font draws it, whether or not a Gujarati
    // face is installed, so the export continues with a missing glyph.
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "ગુજરાતી \u{0a84}"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "Total"})).unwrap();
    s.take_ui_requests();
    let path = std::env::temp_dir().join(format!("gridcraft-missing-font-warning-{}.pdf", std::process::id()));
    let path_text = path.to_str().unwrap();
    let r = s.execute("file.exportPdf", json!({"path": path_text})).unwrap();
    let warning = r["warning"].as_str().expect("the caller gets the warning");
    assert!(warning.contains("Gujarati"), "{warning}");
    let pdf = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    assert!(pdf.starts_with(b"%PDF") && r["bytes"].as_u64() == Some(pdf.len() as u64), "the PDF is written alongside the warning");
    assert!(contains(&pdf, "(Total)"), "the rest of the sheet is drawn");
    assert!(s.take_ui_requests().contains(&crate::UiRequest::Message(warning.into())), "the window shows the same warning");

    let r = s.execute("file.print", json!({})).unwrap();
    assert_eq!(r["warning"].as_str(), Some(warning), "printing warns the same way");
    assert!(crate::io::base64_decode(r["base64"].as_str().unwrap()).unwrap().starts_with(b"%PDF"));

    s.execute("cell.set", json!({"cell": "A1", "input": "Total"})).unwrap();
    assert!(s.execute("file.exportPdf", json!({})).unwrap().get("warning").is_none(), "no warning when everything draws");
}
