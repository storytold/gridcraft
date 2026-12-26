use gridcraft_engine::model::{
    Alignment, BorderLine, BorderStyle, Borders, Color, Fill, Font, HAlign, NumFmt, ReadingOrder, Style, Underline, VAlign, VertAlign,
};
use serde::Serialize;
use serde_json::{Map, Value};

use super::show::ok_cancel;
use super::{Dialog, SheetApp, json, theme};
use crate::i18n::Language;

/// Draws the six-tab Format Cells editor (number, alignment, font, border, fill, protection); the
/// Number tab shows a sample preview, and OK submits only the properties edited in the dialog.
pub(super) fn format_cells(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool) {
    // `d.tab` stays the English name (it is what `open_dialog` and tests pass); only the drawn
    // labels are translated. The Fill tab is keyed by context: the Alignment tab's "Fill" is a
    // different word in some languages.
    let lang = app.ui.language;
    ui.horizontal(|ui| {
        for (tab, key) in [
            ("Number", "Number"),
            ("Alignment", "Alignment"),
            ("Font", "Font"),
            ("Border", "Border"),
            ("Fill", "Format Cells|Fill"),
            ("Protection", "Protection"),
        ] {
            if ui.selectable_label(d.tab == tab, lang.tr(key)).clicked() {
                d.tab = tab.to_string();
            }
        }
    });
    ui.separator();
    let mut st: Style = d.values.get("style").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    match d.tab.as_str() {
        "Number" => number_tab(app, ui, &mut st, &mut d.format_cells_patch),
        "Alignment" => alignment_tab(ui, lang, &mut st.align, &mut d.format_cells_patch),
        "Font" => font_tab(app, ui, &mut st.font, &mut d.format_cells_patch),
        "Border" => border_tab(app, ui, &mut st.borders, &mut d.format_cells_patch),
        "Fill" => fill_tab(app, ui, &mut st.fill, &mut d.format_cells_patch),
        "Protection" => protection_tab(ui, lang, &mut st, &mut d.format_cells_patch),
        _ => {}
    }
    if let Ok(v) = gridcraft_engine::cmd::format::format_cells_style_json(&st) {
        d.values.insert("style".into(), v);
    }
    let mut open = true;
    ok_cancel(ui, confirm, &mut open);
    if *confirm && !d.format_cells_patch.is_empty() {
        app.run_or_alert("home.formatCells", json!({"style": Value::Object(d.format_cells_patch.clone())}));
    }
    if !open {
        app.dialog = None;
        *confirm = true; // closes
    }
}

/// Draws the Number tab, previewing the active cell's value and recording `num_fmt` edits.
fn number_tab(app: &SheetApp, ui: &mut egui::Ui, st: &mut Style, patch: &mut Map<String, Value>) {
    let lang = app.ui.language;
    let sample = app.session.active().and_then(|doc| doc.wb.active().map(|s| s.value(doc.selection.active))).unwrap_or_default();
    let mut code = st.num_fmt.as_str().to_string();
    let mut number_format_edited = false;
    ui.columns(2, |cols| {
        cols[0].label(egui::RichText::new(lang.tr("Category:")).strong());
        for name in ["General", "Number", "Currency", "Accounting", "Short Date", "Long Date", "Time", "Percentage", "Fraction", "Scientific", "Text"]
        {
            let c = if name == "Accounting" {
                gridcraft_engine::cmd::format::preferred_accounting_format(&app.session.prefs)
            } else {
                gridcraft_engine::cmd::format::format_code_for(name).to_string()
            };
            // Any accounting-style code counts as Accounting, as in the ribbon's Number Format
            // box, so a cell formatted before the default currency changed stays highlighted.
            let selected = code == c
                || (name == "Accounting"
                    && gridcraft_engine::display::number_format(&code).kind() == gridcraft_engine::numfmt::FormatKind::Accounting);
            if cols[0].selectable_label(selected, lang.tr(name)).clicked() {
                code = c;
                number_format_edited = true;
            }
        }
        cols[1].label(egui::RichText::new(lang.tr("Sample")).strong());
        let preview = app.session.active().map(|doc| gridcraft_engine::display::format(&sample, &code, &doc.wb).text).unwrap_or_default();
        cols[1].label(egui::RichText::new(preview).font(theme::ui_font(15.0)));
        cols[1].add_space(8.0);
        let label = cols[1].label(lang.tr("Type (custom format code):"));
        number_format_edited |= cols[1].text_edit_singleline(&mut code).labelled_by(label.id).changed();
        for c in [
            "0",
            "0.00",
            "#,##0",
            "#,##0.00",
            "#,##0;[Red]-#,##0",
            "0%",
            "0.00%",
            "0.00E+00",
            "# ?/?",
            "m/d/yyyy",
            "d-mmm-yy",
            "mmmm d, yyyy",
            "h:mm AM/PM",
            "h:mm:ss",
            "[h]:mm:ss",
            "@",
        ] {
            if cols[1].small_button(c).clicked() {
                code = c.to_string();
                number_format_edited = true;
            }
        }
    });
    if number_format_edited {
        st.num_fmt = NumFmt::new(&code);
        set_patch_value(patch, &["num_fmt"], st.num_fmt.as_str());
    }
}

/// Draws the Alignment tab and records only the alignment properties changed by the user.
fn alignment_tab(ui: &mut egui::Ui, lang: Language, st: &mut Alignment, patch: &mut Map<String, Value>) {
    ui.label(egui::RichText::new(lang.tr("Horizontal")).strong());
    ui.horizontal_wrapped(|ui| {
        for (h, n) in [
            (HAlign::General, "General"),
            (HAlign::Left, "Left"),
            (HAlign::Center, "Center"),
            (HAlign::Right, "Right"),
            (HAlign::Fill, "Fill"),
            (HAlign::Justify, "Justify"),
            (HAlign::CenterAcross, "Center Across Selection"),
            (HAlign::Distributed, "Distributed"),
        ] {
            if ui.radio_value(&mut st.h, h, lang.tr(n)).clicked() {
                set_patch_value(patch, &["align", "h"], st.h);
            }
        }
    });
    ui.label(egui::RichText::new(lang.tr("Vertical")).strong());
    ui.horizontal_wrapped(|ui| {
        for (v, n) in [
            (VAlign::Top, "Top"),
            (VAlign::Center, "Center"),
            (VAlign::Bottom, "Bottom"),
            (VAlign::Justify, "Justify"),
            (VAlign::Distributed, "Distributed"),
        ] {
            if ui.radio_value(&mut st.v, v, lang.tr(n)).clicked() {
                set_patch_value(patch, &["align", "v"], st.v);
            }
        }
    });
    ui.label(egui::RichText::new(lang.tr("Reading direction")).strong());
    ui.horizontal_wrapped(|ui| {
        for (order, name) in
            [(ReadingOrder::Context, "Context"), (ReadingOrder::LeftToRight, "Left to right"), (ReadingOrder::RightToLeft, "Right to left")]
        {
            let selected = st.reading_order.unwrap_or_default() == order;
            if ui.radio(selected, lang.tr(name)).clicked() {
                st.reading_order = Some(order);
                set_patch_value(patch, &["align", "reading_order"], order);
            }
        }
    });
    let mut indent = st.indent as f32;
    if ui.add(egui::Slider::new(&mut indent, 0.0..=15.0).text(lang.tr("Indent"))).changed() {
        st.indent = indent as u8;
        set_patch_value(patch, &["align", "indent"], st.indent);
    }
    let mut rot = if st.rotation == 255 { 0.0 } else { st.rotation as f32 };
    if ui.add(egui::Slider::new(&mut rot, -90.0..=90.0).text(lang.tr("Orientation (degrees)"))).changed() {
        st.rotation = rot as i16;
        set_patch_value(patch, &["align", "rotation"], st.rotation);
    }
    if ui.checkbox(&mut st.wrap, lang.tr("Wrap text")).changed() {
        set_patch_value(patch, &["align", "wrap"], st.wrap);
    }
    if ui.checkbox(&mut st.shrink, lang.tr("Shrink to fit")).changed() {
        set_patch_value(patch, &["align", "shrink"], st.shrink);
    }
}

/// Draws the Font tab and records only the font properties changed by the user.
fn font_tab(app: &SheetApp, ui: &mut egui::Ui, st: &mut Font, patch: &mut Map<String, Value>) {
    let lang = app.ui.language;
    egui::ComboBox::from_label(lang.tr("Font")).selected_text(st.name.clone()).show_ui(ui, |ui| {
        for f in crate::fonts::families() {
            if ui.selectable_value(&mut st.name, f.clone(), f.clone()).clicked() {
                set_patch_value(patch, &["font", "name"], &st.name);
            }
        }
    });
    if ui.add(egui::Slider::new(&mut st.size, 6.0..=72.0).text(lang.tr("Size"))).changed() {
        set_patch_value(patch, &["font", "size"], st.size);
    }
    ui.horizontal(|ui| {
        if ui.checkbox(&mut st.bold, lang.tr("Bold")).changed() {
            set_patch_value(patch, &["font", "bold"], st.bold);
        }
        if ui.checkbox(&mut st.italic, lang.tr("Italic")).changed() {
            set_patch_value(patch, &["font", "italic"], st.italic);
        }
        if ui.checkbox(&mut st.strike, lang.tr("Strikethrough")).changed() {
            set_patch_value(patch, &["font", "strike"], st.strike);
        }
    });
    ui.horizontal(|ui| {
        for (u, n) in [
            (Underline::None, "None"),
            (Underline::Single, "Single"),
            (Underline::Double, "Double"),
            (Underline::SingleAccounting, "Single Accounting"),
            (Underline::DoubleAccounting, "Double Accounting"),
        ] {
            if ui.radio_value(&mut st.underline, u, lang.tr(n)).clicked() {
                set_patch_value(patch, &["font", "underline"], st.underline);
            }
        }
    });
    ui.horizontal(|ui| {
        for (vert, label) in [(VertAlign::Baseline, "Normal"), (VertAlign::Superscript, "Superscript"), (VertAlign::Subscript, "Subscript")] {
            if ui.radio_value(&mut st.vert, vert, lang.tr(label)).clicked() {
                set_patch_value(patch, &["font", "vert"], st.vert);
            }
        }
    });
    ui.label(lang.tr("Color:"));
    let colors = app.session.active().map(|doc| doc.wb.theme.colors).unwrap_or_default();
    if let Some(c) = crate::widgets::color_palette(ui, &colors, lang.tr("Automatic")) {
        st.color = if c == "none" { Color::Auto } else { Color::from_hex(&c).unwrap_or_default() };
        set_patch_value(patch, &["font", "color"], st.color);
    }
}

/// Draws the Border tab and records only the border presets or edges clicked by the user.
fn border_tab(app: &SheetApp, ui: &mut egui::Ui, st: &mut Borders, patch: &mut Map<String, Value>) {
    let lang = app.ui.language;
    let line = BorderLine { style: BorderStyle::Thin, color: Color::Auto };
    ui.horizontal(|ui| {
        if ui.button(lang.tr("None")).clicked() {
            *st = Default::default();
            set_patch_value(patch, &["borders"], *st);
        }
        if ui.button(lang.tr("Outline")).clicked() {
            st.top = line;
            st.bottom = line;
            st.left = line;
            st.right = line;
            for side in ["top", "bottom", "left", "right"] {
                set_patch_value(patch, &["borders", side], line);
            }
        }
    });
    for (n, key, slot) in [
        ("Top", "top", &mut st.top),
        ("Bottom", "bottom", &mut st.bottom),
        ("Left", "left", &mut st.left),
        ("Right", "right", &mut st.right),
        ("Diagonal ↘", "diag_down", &mut st.diag_down),
        ("Diagonal ↗", "diag_up", &mut st.diag_up),
    ] {
        let n = lang.tr(n);
        ui.horizontal(|ui| {
            ui.label(format!("{n}:"));
            for (s, label) in [
                (BorderStyle::None, "none"),
                (BorderStyle::Thin, "thin"),
                (BorderStyle::Medium, "medium"),
                (BorderStyle::Thick, "thick"),
                (BorderStyle::Dashed, "dashed"),
                (BorderStyle::Dotted, "dotted"),
                (BorderStyle::Double, "double"),
            ] {
                let label = lang.tr(label);
                let response = ui.selectable_label(slot.style == s, label);
                let selected = slot.style == s;
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, format!("{n} {label}")));
                if response.clicked() {
                    slot.style = s;
                    set_patch_value(patch, &["borders", key, "style"], s);
                }
            }
        });
    }
    let theme = app.session.active().map(|doc| &doc.wb.theme).cloned().unwrap_or_default();
    crate::border_preview::sample(ui, st, &theme);
}

/// Draws the Fill tab and records background colour changes.
fn fill_tab(app: &SheetApp, ui: &mut egui::Ui, st: &mut Fill, patch: &mut Map<String, Value>) {
    let lang = app.ui.language;
    let colors = app.session.active().map(|doc| doc.wb.theme.colors).unwrap_or_default();
    ui.label(lang.tr("Background Color:"));
    if let Some(c) = crate::widgets::color_palette(ui, &colors, lang.tr("No Color")) {
        *st = if c == "none" { Default::default() } else { Fill::solid(Color::from_hex(&c).unwrap_or_default()) };
        set_patch_value(patch, &["fill"], *st);
    }
}

/// Draws the Protection tab and records locked/hidden checkbox changes.
fn protection_tab(ui: &mut egui::Ui, lang: Language, st: &mut Style, patch: &mut Map<String, Value>) {
    if ui.checkbox(&mut st.protection.locked, lang.tr("Locked")).changed() {
        set_patch_value(patch, &["protection", "locked"], st.protection.locked);
    }
    if ui.checkbox(&mut st.protection.hidden, lang.tr("Hidden")).changed() {
        set_patch_value(patch, &["protection", "hidden"], st.protection.hidden);
    }
    ui.label(
        egui::RichText::new(lang.tr("Locking cells or hiding formulas has no effect until you protect the worksheet (Review › Protect Sheet)."))
            .small(),
    );
}

/// Records `value` at the nested `path` inside the partial style patch sent to `home.formatCells`.
fn set_patch_value(patch: &mut Map<String, Value>, path: &[&str], value: impl Serialize) {
    let Ok(serialized) = serde_json::to_value(value) else { return };
    let Some((&last, parents)) = path.split_last() else { return };
    let mut obj = patch;
    for &key in parents {
        let entry = obj.entry(key).or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        let Some(next) = entry.as_object_mut() else { return };
        obj = next;
    }
    obj.insert(last.into(), serialized);
}
