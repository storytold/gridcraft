use super::controls::{act, menu_items};
use super::{Align2, Cat, Rect, Sense, SheetApp, Stroke, StrokeKind, Tokens, Ui, json, pos2, theme, vec2};

/// A gallery of table styles drawn as mini tables.
pub(super) fn table_gallery(app: &mut SheetApp, ui: &mut Ui, cmd: &str) {
    ui.set_width(430.0);
    let Some(wb) = app.session.active().map(|d| d.wb.clone()) else { return };
    for (fam, n) in [("Light", 21u32), ("Medium", 28), ("Dark", 11)] {
        ui.label(egui::RichText::new(fam).strong());
        egui::Grid::new(("tg", fam)).spacing(vec2(4.0, 4.0)).show(ui, |ui| {
            for i in 1..=n {
                let name = format!("TableStyle{fam}{i}");
                let (r, resp) = ui.allocate_exact_size(vec2(54.0, 38.0), Sense::click());
                paint_table_swatch(ui, r, &wb, &name);
                if resp.hovered() {
                    ui.painter().rect_stroke(r.expand(1.5), 2.0, Stroke::new(2.0, Tokens::get(ui.ctx()).cat(Cat::Orange)), StrokeKind::Outside);
                }
                if resp.on_hover_text(&name).clicked() {
                    act(app, cmd, json!({"style": name}));
                    ui.close();
                }
                if i % 7 == 0 {
                    ui.end_row();
                }
            }
        });
    }
}

/// A style's gallery thumbnail: a 5x5 table (header row, banded rows) painted cell by cell from
/// the same look the grid uses.
pub(super) fn paint_table_swatch(ui: &Ui, r: Rect, wb: &gridcraft_engine::model::Workbook, style: &str) {
    use egui::emath::GuiRounding;
    use gridcraft_engine::tables::{TableParts, cell_look, look};
    let lk = look(style);
    let parts = TableParts { header_row: true, totals_row: false, banded_rows: true, banded_cols: false, first_col: false, last_col: false };
    let res = |c: gridcraft_engine::model::Color| c.resolve(&wb.theme).map(theme::color32);
    let p = ui.painter();
    let t = Tokens::get(ui.ctx());
    p.rect_filled(r, 0.0, t.grid_bg);
    let line = |l: gridcraft_engine::model::BorderLine| if l.is_none() { None } else { Some(res(l.color).unwrap_or(t.cell_text)) };
    let n = 5u32;
    let (cw, rh) = (r.width() / n as f32, r.height() / n as f32);
    // Cell edges on whole pixels keep the lines crisp and the rows evenly spaced.
    let ppp = ui.pixels_per_point();
    let at = |start: f32, size: f32, k: u32| (start + size * k as f32).round_to_pixels(ppp);
    for row in 0..n {
        for col in 0..n {
            let (x0, x1) = (at(r.left(), cw, col), at(r.left(), cw, col + 1));
            let cr = Rect::from_min_max(pos2(x0, at(r.top(), rh, row)), pos2(x1, at(r.top(), rh, row + 1)));
            let cl = cell_look(&lk, parts, row, col, n, n);
            if let Some(f) = cl.fill.and_then(res) {
                p.rect_filled(cr, 0.0, f);
            }
            let b = cl.borders;
            // Excel centres the dash in the space inside the cell's own lines, across about half of it.
            let inset = |l: gridcraft_engine::model::BorderLine| if l.is_none() { 0.0 } else { 1.0 };
            let inner = Rect::from_min_max(
                pos2(cr.left() + inset(b.left), cr.top() + inset(b.top)),
                pos2(cr.right() - inset(b.right), cr.bottom() - inset(b.bottom)),
            );
            // When the gap can't split evenly, Excel puts the spare pixel below the dash.
            let top = ((inner.center().y - 0.5) * ppp).floor() / ppp;
            let (mid, half) = (inner.center().x, cw * 0.26);
            let dash = Rect::from_min_max(pos2((mid - half).round_to_pixels(ppp), top), pos2((mid + half).round_to_pixels(ppp), top + 1.0));
            p.rect_filled(dash, 0.0, res(cl.font).unwrap_or(t.cell_text));
            for (side, edge) in [
                (b.top, Rect::from_min_max(cr.left_top(), pos2(cr.right(), cr.top() + 1.0))),
                (b.bottom, Rect::from_min_max(pos2(cr.left(), cr.bottom() - 1.0), cr.right_bottom())),
                (b.left, Rect::from_min_max(cr.left_top(), pos2(cr.left() + 1.0, cr.bottom()))),
                (b.right, Rect::from_min_max(pos2(cr.right() - 1.0, cr.top()), cr.right_bottom())),
            ] {
                if let Some(c) = line(side) {
                    p.rect_filled(edge, 0.0, c);
                }
            }
        }
    }
}

/// Home › Cell Styles: the workbook's custom styles (Custom) above the built-in ones, each drawn
/// as the workbook defines it, then New Cell Style… and Merge Styles….
pub(super) fn cell_style_gallery(app: &mut SheetApp, ui: &mut Ui) {
    ui.set_width(520.0);
    let Some(wb) = app.session.active().map(|d| d.wb.clone()) else { return };
    let lang = app.ui.language;
    // The first of several styles with one name is the one the workbook uses.
    let mut seen = std::collections::HashSet::new();
    let custom: Vec<&str> = wb
        .cell_styles
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| gridcraft_engine::cmd::format::builtin_style_name(name).is_none() && seen.insert(name.to_ascii_lowercase()))
        .collect();
    if !custom.is_empty() {
        ui.label(egui::RichText::new(lang.tr("Custom")).strong());
        // A file can hold thousands of styles: only the rows in view are laid out.
        let rows = custom.len().div_ceil(6);
        egui::ScrollArea::vertical().id_salt("csg-custom").max_height(4.0 * 28.0).show_rows(ui, 24.0, rows, |ui, shown| {
            for row in shown {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for name in custom.iter().skip(row * 6).take(6) {
                        style_swatch(app, ui, &wb, name);
                    }
                });
            }
        });
    }
    let groups: &[(&str, &[&str])] = &[
        ("Good, Bad and Neutral", &["Normal", "Bad", "Good", "Neutral"]),
        ("Data and Model", &["Calculation", "Check Cell", "Explanatory Text", "Input", "Linked Cell", "Note", "Output", "Warning Text"]),
        ("Titles and Headings", &["Heading 1", "Heading 2", "Heading 3", "Heading 4", "Title", "Total"]),
        (
            "Themed Cell Styles",
            &[
                "20% - Accent1",
                "20% - Accent2",
                "20% - Accent3",
                "20% - Accent4",
                "20% - Accent5",
                "20% - Accent6",
                "40% - Accent1",
                "40% - Accent2",
                "40% - Accent3",
                "40% - Accent4",
                "40% - Accent5",
                "40% - Accent6",
                "60% - Accent1",
                "60% - Accent2",
                "60% - Accent3",
                "60% - Accent4",
                "60% - Accent5",
                "60% - Accent6",
                "Accent1",
                "Accent2",
                "Accent3",
                "Accent4",
                "Accent5",
                "Accent6",
            ],
        ),
        ("Number Format", &["Comma", "Comma [0]", "Currency", "Currency [0]", "Percent"]),
    ];
    for (g, names) in groups {
        ui.label(egui::RichText::new(lang.tr(g)).strong());
        egui::Grid::new(("csg", *g)).spacing(vec2(4.0, 4.0)).show(ui, |ui| {
            for (i, n) in names.iter().enumerate() {
                style_swatch(app, ui, &wb, n);
                if (i + 1) % 6 == 0 {
                    ui.end_row();
                }
            }
        });
    }
    ui.separator();
    menu_items(app, ui, &[("New Cell Style…", "dialog:newCellStyle", json!({})), ("Merge Styles…", "dialog:mergeStyles", json!({}))]);
}

/// One style of the Cell Styles gallery, drawn with its fill, bottom border and font; a click
/// applies it to the selection. A built-in style keeps its English name: it is stored in the
/// workbook and sent by `home.cellStyle`, so only the painted label is translated. A custom
/// style's name is the user's own and shows as it is.
fn style_swatch(app: &mut SheetApp, ui: &mut Ui, wb: &gridcraft_engine::model::Workbook, name: &str) {
    let t = Tokens::get(ui.ctx());
    let label = gridcraft_engine::cmd::format::builtin_style_name(name).map_or(name, |builtin| app.ui.language.tr(builtin));
    let st = gridcraft_engine::cmd::format::named_cell_style(wb, name).unwrap_or_default();
    let (r, resp) = ui.allocate_exact_size(vec2(82.0, 24.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let fill = st
        .fill
        .fg
        .resolve(&wb.theme)
        .filter(|_| st.fill.pattern != gridcraft_engine::model::PatternType::None)
        .map(theme::color32)
        .unwrap_or(t.grid_bg);
    ui.painter().rect_filled(r, 0.0, fill);
    ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0, t.separator), StrokeKind::Inside);
    if !st.borders.bottom.is_none() {
        let c = st.borders.bottom.color.resolve(&wb.theme).map(theme::color32).unwrap_or(t.cell_text);
        ui.painter()
            .line_segment([r.left_bottom() + vec2(0.0, -1.5), r.right_bottom() + vec2(0.0, -1.5)], Stroke::new(st.borders.bottom.style.width(), c));
    }
    let col = st.font.color.resolve(&wb.theme).map(theme::color32).unwrap_or(t.cell_text);
    let fam = theme::cell_family(&st.font.name, st.font.bold, st.font.italic);
    // A long custom name is cut at the swatch's edge.
    ui.painter().with_clip_rect(r.shrink(1.0)).text(
        r.left_center() + vec2(4.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        egui::FontId::new((st.font.size).clamp(10.0, 15.0), fam),
        col,
    );
    if resp.hovered() {
        ui.painter().rect_stroke(r.expand(1.5), 2.0, Stroke::new(2.0, t.cat(Cat::Orange)), StrokeKind::Outside);
    }
    if resp.on_hover_text(label).clicked() {
        act(app, "home.cellStyle", json!({"name": name}));
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use super::cell_style_gallery;
    use crate::SheetApp;
    use crate::i18n::Language;
    use egui_kittest::kittest::{NodeT as _, Queryable};
    use serde_json::json;

    /// Every text a frame painted, at any depth.
    fn painted_text(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    painted_text(s, out);
                }
            }
            _ => {}
        }
    }

    /// The gallery paints its group headings and style names through the interface language, while
    /// the English built-in names stay what `home.cellStyle` receives.
    #[test]
    fn gallery_labels_are_translated() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("app.language.set", serde_json::json!({"language": "ja"})).unwrap();
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| cell_style_gallery(&mut app, ui));
        output.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            painted_text(&clipped.shape, &mut texts);
        }
        for english in ["Good, Bad and Neutral", "Heading 1"] {
            let translated = Language::Ja.tr(english);
            assert_ne!(translated, english, "the Japanese catalog translates {english:?}");
            assert!(texts.iter().any(|t| t == translated), "the gallery paints {translated:?}; painted: {texts:?}");
            assert!(!texts.iter().any(|t| t == english), "the gallery no longer paints {english:?}");
        }
    }

    /// Each swatch is a button named with its translated label, and activating it applies the
    /// English built-in style (`home.cellStyle`'s key), not the painted translation (#4249).
    #[test]
    fn gallery_swatches_are_named_buttons_and_activate_their_builtin_style() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("app.language.set", json!({"language": "ja"})).unwrap();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(600.0, 800.0))
            .allow_missing_glyphs()
            .build_ui_state(|ui, app: &mut SheetApp| cell_style_gallery(app, ui), app);
        h.run_steps(2);
        let label = Language::Ja.tr("Heading 1");
        let swatch = h.get_by_label(label);
        assert_eq!(swatch.accesskit_node().role(), egui::accesskit::Role::Button, "the swatch is a button");
        swatch.click();
        h.run_steps(2);
        let cell = h.state_mut().session.execute("cell.get", json!({"cell": "A1"})).unwrap();
        assert_eq!(cell["style"]["font"]["size"], json!(15.0), "Heading 1's size");
        assert_eq!(cell["style"]["font"]["bold"], json!(true), "Heading 1's weight");
    }
}
