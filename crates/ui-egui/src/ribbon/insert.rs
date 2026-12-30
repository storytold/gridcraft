use super::controls::{act, anchor_keytip, control_keytip, invoke, popup_command, sep};
use super::{
    Align2, Icon, Rect, Sense, SheetApp, Stroke, StrokeKind, Tokens, Ui, big_button, big_split_button, icons, json, pos2, small_button,
    small_toggle_button, vec2,
};

/// The distinct miniature drawn beside a Shapes menu label. Painting and the
/// regression below share this mapping, so a kind cannot lose its preview
/// without the test noticing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShapePreview {
    Rectangle,
    RoundedRectangle,
    Ellipse,
    Triangle,
    Line,
    Arrow,
    TextBox,
}

fn preview_kind(kind: &str) -> ShapePreview {
    match kind {
        "rectangle" => ShapePreview::Rectangle,
        "roundedRectangle" => ShapePreview::RoundedRectangle,
        "ellipse" => ShapePreview::Ellipse,
        "triangle" => ShapePreview::Triangle,
        "line" => ShapePreview::Line,
        "arrow" => ShapePreview::Arrow,
        "textBox" => ShapePreview::TextBox,
        _ => ShapePreview::Rectangle,
    }
}

/// One named, focusable button per row: the miniature is painted inside the
/// same response as its label, so pointer, keyboard and assistive access
/// still act on a single control.
fn shape_preview_button(ui: &mut Ui, label: &str, kind: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let text_width = ui.painter().layout_no_wrap(label.to_string(), crate::theme::ui_font(12.5), t.text).size().x;
    let response = ui.add(egui::Button::new("").frame(false).min_size(vec2(36.0 + text_width + 16.0, 28.0)));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    if response.hovered() {
        ui.painter().rect_filled(response.rect, 4.0, t.hover);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(response.rect, 4.0, Stroke::new(1.5, t.accent), StrokeKind::Inside);
    }
    let preview = Rect::from_center_size(pos2(response.rect.left() + 18.0, response.rect.center().y), vec2(22.0, 16.0));
    paint_shape_preview(ui.painter(), preview, preview_kind(kind), t.text, t.accent_soft);
    ui.painter().text(pos2(response.rect.left() + 36.0, response.rect.center().y), Align2::LEFT_CENTER, label, crate::theme::ui_font(12.5), t.text);
    response
}

fn paint_shape_preview(painter: &egui::Painter, rect: Rect, preview: ShapePreview, color: egui::Color32, fill: egui::Color32) {
    let outline = Stroke::new(1.5, color);
    match preview {
        ShapePreview::Rectangle => {
            painter.rect_filled(rect, 0.0, fill);
            painter.rect_stroke(rect, 0.0, outline, StrokeKind::Inside);
        }
        ShapePreview::RoundedRectangle => {
            painter.rect_filled(rect, 5.0, fill);
            painter.rect_stroke(rect, 5.0, outline, StrokeKind::Inside);
        }
        ShapePreview::Ellipse => {
            painter.add(egui::Shape::ellipse_filled(rect.center(), rect.size() / 2.0, fill));
            painter.add(egui::Shape::ellipse_stroke(rect.center(), rect.size() / 2.0, outline));
        }
        ShapePreview::Triangle => {
            painter.add(egui::Shape::convex_polygon(vec![pos2(rect.center().x, rect.top()), rect.right_bottom(), rect.left_bottom()], fill, outline));
        }
        ShapePreview::Line => {
            painter.line_segment([rect.left_top(), rect.right_bottom()], outline);
        }
        ShapePreview::Arrow => {
            painter.line_segment([rect.left_top(), rect.right_bottom()], outline);
            let d = (rect.right_bottom() - rect.left_top()).normalized();
            let n = vec2(-d.y, d.x);
            let tip = rect.right_bottom();
            painter.add(egui::Shape::convex_polygon(vec![tip, tip - d * 7.0 + n * 3.5, tip - d * 7.0 - n * 3.5], color, Stroke::NONE));
        }
        ShapePreview::TextBox => {
            painter.rect_stroke(rect, 0.0, outline, StrokeKind::Inside);
            painter.line_segment([pos2(rect.left() + 4.0, rect.center().y - 3.0), pos2(rect.right() - 4.0, rect.center().y - 3.0)], outline);
            painter.line_segment([pos2(rect.left() + 4.0, rect.center().y + 3.0), pos2(rect.right() - 8.0, rect.center().y + 3.0)], outline);
        }
    }
}

/// The Shapes popup rows, in display order: each label is the exact name the
/// popup paints and each kind is the exact `insert.shape` payload it sends.
const SHAPES_MENU: &[(&str, &str)] = &[
    ("Rectangle", "rectangle"),
    ("Rounded Rectangle", "roundedRectangle"),
    ("Oval", "ellipse"),
    ("Triangle", "triangle"),
    ("Line", "line"),
    ("Arrow", "arrow"),
    ("Text Box", "textBox"),
];

/// Draws the Insert tab: PivotTable, Table, Pictures, Shapes, Icons, charts, slicer, sparklines, form controls (button, slider, spin button), checkbox, links, comments, text box, header/footer and symbols.
pub(super) fn insert(app: &mut SheetApp, ui: &mut Ui) {
    let __k = big_button(ui, Icon::PivotTable, "PivotTable", "PivotTable", false);
    control_keytip(app, ui, &__k, "insert.pivotTable");
    if __k.clicked() {
        act(app, "insert.pivotTable", json!({}));
    }
    let __k = big_button(ui, Icon::Table, "Table", "Table", false);
    control_keytip(app, ui, &__k, "insert.table");
    if __k.clicked() {
        act(app, "insert.table", json!({}));
    }
    sep(ui);
    let pic = big_button(ui, Icon::Picture, "Pictures", "Insert a picture", true);
    anchor_keytip(app, ui, &pic, &["insert.picture"]);
    pic.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "Pictures"));
    egui::Popup::menu(&pic).show(|ui| {
        for (label, placement) in [("Place in Cell", "cell"), ("Place over Cells", "overCells")] {
            if ui.button(label).clicked() {
                app.open_dialog("insertPicture", json!({"placement": placement}));
                ui.close();
            }
        }
    });
    let shapes = big_button(ui, Icon::Shapes, "Shapes", "Shapes", true);
    anchor_keytip(app, ui, &shapes, &["insert.shape"]);
    egui::Popup::menu(&shapes).show(|ui| {
        for (label, kind) in SHAPES_MENU {
            if shape_preview_button(ui, label, kind).clicked() {
                act(app, "insert.shape", json!({"kind": kind}));
            }
        }
    });
    let icn = big_button(ui, Icon::Theme, "Icons", "Insert an icon", true);
    anchor_keytip(app, ui, &icn, &["insert.icons"]);
    egui::Popup::menu(&icn).show(|ui| {
        ui.set_width(260.0);
        egui::Grid::new("icon_lib").show(ui, |ui| {
            for (i, (name, icon)) in icons::LIBRARY.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(r, 4.0, Tokens::get(ui.ctx()).hover);
                }
                icons::paint(ui.painter(), r.shrink(6.0), *icon, Tokens::get(ui.ctx()).text);
                if resp.on_hover_text(*name).clicked() {
                    act(app, "insert.icons", json!({"name": name}));
                    ui.close();
                }
                if (i + 1) % 6 == 0 {
                    ui.end_row();
                }
            }
        });
    });
    sep(ui);
    let __k = big_button(ui, Icon::Chart, "Recommended\nCharts", "Recommended Charts", false);
    control_keytip(app, ui, &__k, "insert.recommendedCharts");
    if __k.clicked() {
        // Menu-style: with no chart type, run_or_alert opens the Insert Chart dialog.
        act(app, "insert.recommendedCharts", json!({}));
    }
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            for (icon, tip, cid, subs) in [
                (
                    Icon::ChartBar,
                    "Column or Bar",
                    "insert.chart.column",
                    vec![
                        ("Clustered Column", "column", ""),
                        ("Stacked Column", "column", "stacked"),
                        ("100% Stacked Column", "column", "stacked100"),
                        ("Clustered Bar", "bar", ""),
                        ("Stacked Bar", "bar", "stacked"),
                        ("100% Stacked Bar", "bar", "stacked100"),
                    ],
                ),
                (
                    Icon::ChartLine,
                    "Line or Area",
                    "insert.chart.line",
                    vec![
                        ("Line", "line", ""),
                        ("Line with Markers", "line", "markers"),
                        ("Stacked Line", "line", "stacked"),
                        ("100% Stacked Line", "line", "stacked100"),
                        ("100% Stacked Line with Markers", "line", "stacked100Markers"),
                        ("Area", "area", ""),
                        ("Stacked Area", "area", "stacked"),
                        ("100% Stacked Area", "area", "stacked100"),
                    ],
                ),
                (Icon::ChartPie, "Pie or Doughnut", "insert.chart.pie", vec![("Pie", "pie", ""), ("Doughnut", "doughnut", "")]),
            ] {
                let r = small_button(ui, icon, "", tip, true);
                control_keytip(app, ui, &r, cid);
                let forced_c = invoke(app, cid);
                egui::Popup::menu(&r).open_memory(popup_command(forced_c, r.clicked())).show(|ui| {
                    for (label, k, s) in &subs {
                        if ui.button(*label).clicked() {
                            act(app, "insert.chart", json!({"type": k, "subtype": s}));
                        }
                    }
                });
            }
        });
        ui.horizontal(|ui| {
            for (icon, tip, cid, subs) in [
                (
                    Icon::ChartScatter,
                    "Scatter or Bubble",
                    "insert.chart.scatter",
                    vec![("Scatter", "scatter", ""), ("Scatter with Lines", "scatter", "lines"), ("Bubble", "bubble", "")],
                ),
                (
                    Icon::Chart,
                    "Statistic",
                    "insert.chart.statistic",
                    vec![("Histogram", "histogram", ""), ("Pareto", "pareto", ""), ("Box & Whisker", "boxWhisker", "")],
                ),
                (
                    Icon::Theme,
                    "Hierarchy & more",
                    "insert.chart.hierarchy",
                    vec![
                        ("Treemap", "treemap", ""),
                        ("Sunburst", "sunburst", ""),
                        ("Waterfall", "waterfall", ""),
                        ("Funnel", "funnel", ""),
                        ("Radar", "radar", ""),
                        ("Stock", "stock", ""),
                        ("Combo", "combo", ""),
                    ],
                ),
            ] {
                let r = small_button(ui, icon, "", tip, true);
                control_keytip(app, ui, &r, cid);
                let forced_c = invoke(app, cid);
                egui::Popup::menu(&r).open_memory(popup_command(forced_c, r.clicked())).show(|ui| {
                    for (label, k, s) in &subs {
                        if ui.button(*label).clicked() {
                            act(app, "insert.chart", json!({"type": k, "subtype": s}));
                        }
                    }
                });
            }
        });
    });
    sep(ui);
    if big_button(ui, Icon::Filter, "Slicer", "Insert a slicer to filter a table", false).clicked() {
        act(app, "insert.slicer", json!({}));
    }
    sep(ui);
    let sp = big_button(ui, Icon::Sparkline, "Sparklines", "Sparklines", true);
    anchor_keytip(app, ui, &sp, &["dialog:sparkline"]);
    egui::Popup::menu(&sp).show(|ui| {
        for (label, kind) in [("Line", "line"), ("Column", "column"), ("Win/Loss", "winLoss")] {
            if ui.button(label).clicked() {
                app.open_dialog("sparkline", json!({"type": kind}));
            }
        }
    });
    sep(ui);
    // Form controls: draw a button, slider or spin button on the sheet (a click places it at its
    // default size). Their key tips run the command at the active cell.
    use gridcraft_engine::model::ControlKind;
    let placing = app.grid.placing;
    ui.vertical(|ui| {
        for (icon, kind, label, tip, id) in [
            (Icon::Button, ControlKind::Button, "Button", "Draw a button that runs a macro or a command", "insert.button"),
            (Icon::Slider, ControlKind::Slider, "Slider", "Draw a slider that sets a whole number in a linked cell", "insert.slider"),
            (Icon::Spin, ControlKind::Spin, "Spin Button", "Draw a spin button that steps a whole number in a linked cell", "insert.spinButton"),
        ] {
            let on = placing == Some(kind);
            let r = small_toggle_button(ui, icon, label, tip, on);
            control_keytip(app, ui, &r, id);
            if r.clicked() {
                app.grid.placing = if placing == Some(kind) { None } else { Some(kind) };
                app.selected_object = None;
            }
        }
    });
    sep(ui);
    // Cell Controls.
    if big_button(ui, Icon::Checkbox, "Checkbox", "Insert checkboxes in the selected cells", false).clicked() {
        act(app, "insert.checkbox", json!({}));
    }
    sep(ui);
    let __k = big_button(ui, Icon::Link, "Link", "Insert Link", false);
    control_keytip(app, ui, &__k, "dialog:insertLink");
    if __k.clicked() {
        app.open_dialog("insertLink", json!({}));
    }
    let __k = big_button(ui, Icon::Comment, "Comment", "New Comment", false);
    control_keytip(app, ui, &__k, "dialog:comment");
    if __k.clicked() {
        app.open_dialog("comment", json!({"threaded": true}));
    }
    sep(ui);
    let __k = big_button(ui, Icon::TextBox, "Text\nBox", "Text Box", false);
    control_keytip(app, ui, &__k, "insert.textBox");
    if __k.clicked() {
        act(app, "insert.textBox", json!({}));
    }
    // Two lines like its neighbours, so the Insert tab stays as wide as before; the translated label is split, the catalog key is one line.
    let label = app.ui.language.tr("Decorative Text").replacen(' ', "\n", 1);
    let wa = big_button(ui, Icon::WordArt, &label, "Decorative Text", true);
    anchor_keytip(app, ui, &wa, &["insert.wordArt"]);
    // Menu invocation shows the style gallery; the command itself never opens a dialog.
    egui::Popup::menu(&wa).show(|ui| crate::wordart::gallery(app, ui));
    let __k = big_button(ui, Icon::PageLayout, "Header &\nFooter", "Header & Footer", false);
    control_keytip(app, ui, &__k, "dialog:headerFooter");
    if __k.clicked() {
        // As in Excel: Page Layout view, editing the header in place (the dialog is under Page Setup).
        crate::paper_view::start_editing(app);
    }
    // Symbols: Equation, then Symbol.
    sep(ui);
    let (eq, eq_menu) = big_split_button(ui, Icon::Equation, "Equation", "Insert an equation, or pick one from the gallery");
    control_keytip(app, ui, &eq, "dialog:equation");
    if eq.clicked() {
        app.open_dialog("equation", json!({}));
    }
    egui::Popup::menu(&eq_menu).show(|ui| {
        ui.set_width(300.0);
        if ui.add(egui::Button::new(app.ui.language.tr("Insert New Equation...")).frame(false).min_size(vec2(290.0, 24.0))).clicked() {
            app.open_dialog("equation", json!({}));
            ui.close();
        }
        ui.separator();
        if let Some(latex) = crate::equation::gallery(ui) {
            act(app, "insert.equation", json!({"latex": latex}));
            ui.close();
        }
    });
    let sym = big_button(ui, Icon::Symbol, "Symbol", "Symbol", true);
    control_keytip(app, ui, &sym, "insert.symbol");
    // Opened by its key tip too (Alt+I, S): the gallery picks the symbol, nothing is inserted before.
    let forced = invoke(app, "insert.symbol");
    egui::Popup::menu(&sym).open_memory(popup_command(forced, sym.clicked())).show(|ui| {
        ui.set_width(260.0);
        ui.horizontal_wrapped(|ui| {
            for ch in [
                "€", "£", "¥", "©", "®", "™", "±", "≠", "≤", "≥", "÷", "×", "∞", "µ", "α", "β", "π", "Σ", "Ω", "°", "•", "…", "→", "←", "↑", "↓",
                "✓", "★", "½", "¼",
            ] {
                // No bundled face has ✓: the button paints a code-drawn check instead of a tofu box.
                if crate::widgets::glyph_button(ui, ch.chars().next().unwrap_or('?'), &format!("Insert {ch}")).clicked() {
                    act(app, "insert.symbol", json!({"char": ch}));
                }
            }
        });
    });
}

pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui) {
    let tool = app.session.draw_tool.clone();
    let __k = big_button(ui, Icon::Shapes, "Select\nObjects", "Select and move ink and shapes", false);
    control_keytip(app, ui, &__k, "draw.lasso");
    if __k.clicked() {
        act(app, "draw.lasso", json!({}));
    }
    sep(ui);
    for (label, color) in [("Pen\nBlue", "#1F5FC9"), ("Pen\nBlack", "#000000"), ("Pen\nRed", "#D13B2F"), ("Highlighter", "#F2E33A")] {
        let on = tool == "pen" && app.session.draw_color.eq_ignore_ascii_case(color);
        let r = big_button(ui, Icon::Pen, label, "Draw with ink", false);
        if on {
            ui.painter().rect_stroke(r.rect, 5.0, Stroke::new(2.0, Tokens::get(ui.ctx()).accent), StrokeKind::Inside);
        }
        if r.clicked() {
            let width = if label == "Highlighter" { 12.0 } else { 2.0 };
            act(app, "draw.pen", json!({"on": !on, "color": color, "width": width}));
        }
    }
    let er = big_button(ui, Icon::Eraser, "Eraser", "Erase ink strokes", false);
    if tool == "eraser" {
        ui.painter().rect_stroke(er.rect, 5.0, Stroke::new(2.0, Tokens::get(ui.ctx()).accent), StrokeKind::Inside);
    }
    if er.clicked() {
        act(app, "draw.eraser", json!({}));
    }
    sep(ui);
    let __k = big_button(ui, Icon::Shapes, "Ink to\nShape", "Convert the last ink stroke to a shape", false);
    control_keytip(app, ui, &__k, "draw.inkToShape");
    if __k.clicked() {
        act(app, "draw.inkToShape", json!({}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Meaningful painted properties of one rendered row, not raw pixels or
    /// shape order: which outline families appear and how many free lines.
    #[derive(Debug, PartialEq, Eq)]
    struct Signature {
        plain_rect: bool,
        rounded_rect: bool,
        ellipse: bool,
        path: bool,
        line_segments: usize,
    }

    fn collect(shape: &egui::Shape, sig: &mut Signature, texts: &mut Vec<String>, preview: Rect) {
        match shape {
            // Ignore larger background rectangles painted around this row's preview.
            egui::Shape::Rect(r) if preview.contains_rect(r.rect) => {
                if r.corner_radius.nw > 0 {
                    sig.rounded_rect = true;
                } else {
                    sig.plain_rect = true;
                }
            }
            egui::Shape::Ellipse(_) => sig.ellipse = true,
            egui::Shape::Path(_) => sig.path = true,
            egui::Shape::LineSegment { .. } => sig.line_segments += 1,
            egui::Shape::Text(t) => texts.push(t.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    collect(s, sig, texts, preview);
                }
            }
            _ => {}
        }
    }

    /// Renders one production row offscreen through `shape_preview_button`,
    /// the same function the Shapes popup calls, and reports its response
    /// rect, painted label and preview signature.
    fn render_row(label: &str, kind: &str) -> (Rect, Signature, Vec<String>) {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::pinned_font_definitions());
        let rects = RefCell::new(Vec::new());
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0))), ..Default::default() };
        let mut output = ctx.run_ui(raw, |ui| {
            let response = shape_preview_button(ui, label, kind);
            rects.borrow_mut().push(response.rect);
        });
        output.textures_delta.clear();
        let rects = rects.into_inner();
        assert_eq!(rects.len(), 1, "one row renders exactly one response");
        let preview = Rect::from_center_size(pos2(rects[0].left() + 18.0, rects[0].center().y), vec2(22.0, 16.0));
        let mut sig = Signature { plain_rect: false, rounded_rect: false, ellipse: false, path: false, line_segments: 0 };
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut sig, &mut texts, preview);
        }
        (rects[0], sig, texts)
    }

    #[test]
    fn shapes_menu_rows_paint_distinct_previews_beside_exact_labels() {
        assert_eq!(SHAPES_MENU.len(), 7, "the popup keeps its seven existing rows");
        let mut signatures = Vec::new();
        for &(label, kind) in SHAPES_MENU {
            let (rect, sig, texts) = render_row(label, kind);
            assert!(texts.iter().any(|t| t == label), "{kind} row paints its exact label {label:?}; painted: {texts:?}");
            assert!(rect.width() > 36.0, "{kind} response leaves room beside the preview for its label");
            assert!(rect.height() >= 28.0, "{kind} response keeps the row height");
            signatures.push((kind, sig));
        }
        let by_kind = |kind: &str| signatures.iter().find(|(k, _)| *k == kind).map(|(_, s)| s).expect(kind);
        // Close pairs the miniature must not collapse: corner style, arrowhead,
        // and text lines inside a box versus an empty rectangle.
        assert!(by_kind("rectangle").plain_rect && !by_kind("rectangle").rounded_rect && by_kind("rectangle").line_segments == 0);
        assert!(by_kind("roundedRectangle").rounded_rect && !by_kind("roundedRectangle").plain_rect);
        assert!(by_kind("ellipse").ellipse && !by_kind("ellipse").path);
        assert!(by_kind("triangle").path && by_kind("triangle").line_segments == 0);
        assert!(by_kind("line").line_segments >= 1 && !by_kind("line").path);
        assert!(by_kind("arrow").line_segments >= 1 && by_kind("arrow").path);
        assert!(by_kind("textBox").plain_rect && by_kind("textBox").line_segments >= 2 && !by_kind("textBox").path);
        for (i, (kind, sig)) in signatures.iter().enumerate() {
            assert!(!signatures[..i].iter().any(|(_, other)| other == sig), "{kind} preview is indistinguishable from an earlier row");
        }
    }
}
