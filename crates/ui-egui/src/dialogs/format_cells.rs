use super::show::ok_cancel;
use super::{Dialog, SheetApp, json, theme};

/// Draws the six-tab Format Cells editor (number, alignment, font, border, fill, protection); the Number tab shows a sample preview, and the style draft updates.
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
    let mut st: gridcraft_engine::model::Style = d.values.get("style").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    let sample = app.session.active().and_then(|doc| doc.wb.active().map(|s| s.value(doc.selection.active))).unwrap_or_default();
    match d.tab.as_str() {
        "Number" => {
            let mut code = st.num_fmt.as_str().to_string();
            let mut number_format_edited = false;
            let locale = lang.format_locale();
            if d.format_code_language != Some(lang) {
                d.format_code_draft = None;
                d.format_code_cursor = None;
                d.format_code_history.clear();
                d.format_code_history_cursor = None;
                d.format_code_language = Some(lang);
            }
            if d.format_code_canonical.as_deref() != Some(code.as_str()) {
                d.format_code_draft = None;
                d.format_code_cursor = None;
                d.format_code_history.clear();
                d.format_code_history_cursor = None;
                d.format_code_canonical = Some(code.clone());
            }
            if d.format_code_history.is_empty() {
                d.format_code_history.push((locale.display(&code), code.clone()));
                d.format_code_history_cursor = Some(0);
            }
            ui.columns(2, |cols| {
                cols[0].label(egui::RichText::new(lang.tr("Category:")).strong());
                for name in
                    ["General", "Number", "Currency", "Accounting", "Short Date", "Long Date", "Time", "Percentage", "Fraction", "Scientific", "Text"]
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
                        d.format_code_canonical = Some(code.clone());
                        number_format_edited = true;
                        d.format_code_draft = Some(locale.display(&code));
                        d.format_code_cursor = None;
                        d.format_code_history = vec![(locale.display(&code), code.clone())];
                        d.format_code_history_cursor = Some(0);
                    }
                }
                cols[1].label(egui::RichText::new(lang.tr("Sample")).strong());
                let preview = app.session.active().map(|doc| gridcraft_engine::display::format(&sample, &code, &doc.wb).text).unwrap_or_default();
                cols[1].label(egui::RichText::new(preview).font(theme::ui_font(15.0)));
                cols[1].add_space(8.0);
                let label = cols[1].label(lang.tr("Type (custom format code):"));
                let previous_shown = d.format_code_draft.clone().unwrap_or_else(|| locale.display(&code));
                let mut shown = previous_shown.clone();
                let (undo, redo) = cols[1].input(|input| {
                    input.events.iter().fold((false, false), |(undo, redo), event| match event {
                        egui::Event::Key { key: egui::Key::Z, pressed: true, modifiers, .. }
                            if modifiers.matches_logically(egui::Modifiers::SHIFT | egui::Modifiers::COMMAND) =>
                        {
                            (undo, true)
                        }
                        egui::Event::Key { key: egui::Key::Z, pressed: true, modifiers, .. }
                            if modifiers.matches_logically(egui::Modifiers::COMMAND) =>
                        {
                            (true, redo)
                        }
                        egui::Event::Key { key: egui::Key::Y, pressed: true, modifiers, .. }
                            if modifiers.matches_logically(egui::Modifiers::COMMAND) =>
                        {
                            (undo, true)
                        }
                        _ => (undo, redo),
                    })
                });
                let output = egui::TextEdit::singleline(&mut shown).id(egui::Id::unique("gridcraft.format_cells.number_code")).show(&mut cols[1]);
                let changed = output.response.changed();
                let cursor = output.cursor_range.map(|range| (usize::from(range.secondary.index), usize::from(range.primary.index)));
                output.response.response.clone().labelled_by(label.id);
                if changed {
                    let history_index = if undo {
                        d.format_code_history_cursor
                            .and_then(|current| d.format_code_history[..current].iter().rposition(|(draft, _)| draft == &shown))
                    } else if redo {
                        d.format_code_history_cursor.and_then(|current| {
                            d.format_code_history.get(current + 1..)?.iter().position(|(draft, _)| draft == &shown).map(|offset| current + offset + 1)
                        })
                    } else {
                        None
                    };
                    if let Some(index) = history_index {
                        code = d.format_code_history[index].1.clone();
                        d.format_code_history_cursor = Some(index);
                    } else {
                        if let Some(current) = d.format_code_history_cursor {
                            d.format_code_history.truncate(current + 1);
                        }
                        code = locale.canonical_edit_from(&shown, &code, &previous_shown, d.format_code_cursor);
                        d.format_code_history.push((shown.clone(), code.clone()));
                        d.format_code_history_cursor = Some(d.format_code_history.len() - 1);
                        // Keep this alongside egui's 100-entry TextEdit undo stack.
                        if d.format_code_history.len() > 100 {
                            d.format_code_history.remove(0);
                            d.format_code_history_cursor = d.format_code_history_cursor.map(|current| current.saturating_sub(1));
                        }
                    }
                    d.format_code_canonical = Some(code.clone());
                    number_format_edited = true;
                }
                d.format_code_draft = Some(shown);
                d.format_code_cursor = cursor;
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
                    if cols[1].small_button(locale.display(c)).clicked() {
                        code = c.to_string();
                        number_format_edited = true;
                        d.format_code_draft = Some(locale.display(c));
                        d.format_code_cursor = None;
                        d.format_code_history = vec![(locale.display(c), code.clone())];
                        d.format_code_history_cursor = Some(0);
                    }
                }
            });
            if number_format_edited {
                st.num_fmt = gridcraft_engine::model::NumFmt::new(&code);
            }
        }
        "Alignment" => {
            use gridcraft_engine::model::{HAlign, ReadingOrder, VAlign};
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
                    ui.radio_value(&mut st.align.h, h, lang.tr(n));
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
                    ui.radio_value(&mut st.align.v, v, lang.tr(n));
                }
            });
            ui.label(egui::RichText::new(lang.tr("Reading direction")).strong());
            ui.horizontal_wrapped(|ui| {
                for (order, name) in
                    [(ReadingOrder::Context, "Context"), (ReadingOrder::LeftToRight, "Left to right"), (ReadingOrder::RightToLeft, "Right to left")]
                {
                    let selected = st.align.reading_order.unwrap_or_default() == order;
                    if ui.radio(selected, lang.tr(name)).clicked() {
                        st.align.reading_order = Some(order);
                    }
                }
            });
            let mut indent = st.align.indent as f32;
            ui.add(egui::Slider::new(&mut indent, 0.0..=15.0).text(lang.tr("Indent")));
            st.align.indent = indent as u8;
            let mut rot = if st.align.rotation == 255 { 0.0 } else { st.align.rotation as f32 };
            ui.add(egui::Slider::new(&mut rot, -90.0..=90.0).text(lang.tr("Orientation (degrees)")));
            st.align.rotation = rot as i16;
            ui.checkbox(&mut st.align.wrap, lang.tr("Wrap text"));
            ui.checkbox(&mut st.align.shrink, lang.tr("Shrink to fit"));
        }
        "Font" => {
            egui::ComboBox::from_label(lang.tr("Font")).selected_text(st.font.name.clone()).show_ui(ui, |ui| {
                for f in crate::fonts::families() {
                    ui.selectable_value(&mut st.font.name, f.clone(), f.clone());
                }
            });
            ui.add(egui::Slider::new(&mut st.font.size, 6.0..=72.0).text(lang.tr("Size")));
            ui.horizontal(|ui| {
                ui.checkbox(&mut st.font.bold, lang.tr("Bold"));
                ui.checkbox(&mut st.font.italic, lang.tr("Italic"));
                ui.checkbox(&mut st.font.strike, lang.tr("Strikethrough"));
            });
            use gridcraft_engine::model::{Underline, VertAlign};
            ui.horizontal(|ui| {
                for (u, n) in [
                    (Underline::None, "None"),
                    (Underline::Single, "Single"),
                    (Underline::Double, "Double"),
                    (Underline::SingleAccounting, "Single Accounting"),
                    (Underline::DoubleAccounting, "Double Accounting"),
                ] {
                    ui.radio_value(&mut st.font.underline, u, lang.tr(n));
                }
            });
            ui.horizontal(|ui| {
                ui.radio_value(&mut st.font.vert, VertAlign::Baseline, lang.tr("Normal"));
                ui.radio_value(&mut st.font.vert, VertAlign::Superscript, lang.tr("Superscript"));
                ui.radio_value(&mut st.font.vert, VertAlign::Subscript, lang.tr("Subscript"));
            });
            ui.label(lang.tr("Color:"));
            let colors = app.session.active().map(|doc| doc.wb.theme.colors).unwrap_or_default();
            if let Some(c) = crate::widgets::color_palette(ui, &colors, lang.tr("Automatic")) {
                st.font.color =
                    if c == "none" { gridcraft_engine::model::Color::Auto } else { gridcraft_engine::model::Color::from_hex(&c).unwrap_or_default() };
            }
        }
        "Border" => {
            use gridcraft_engine::model::{BorderLine, BorderStyle};
            let line = BorderLine { style: BorderStyle::Thin, color: gridcraft_engine::model::Color::Auto };
            ui.horizontal(|ui| {
                if ui.button(lang.tr("None")).clicked() {
                    st.borders = Default::default();
                }
                if ui.button(lang.tr("Outline")).clicked() {
                    st.borders.top = line;
                    st.borders.bottom = line;
                    st.borders.left = line;
                    st.borders.right = line;
                }
            });
            for (n, slot) in [
                ("Top", &mut st.borders.top),
                ("Bottom", &mut st.borders.bottom),
                ("Left", &mut st.borders.left),
                ("Right", &mut st.borders.right),
                ("Diagonal ↘", &mut st.borders.diag_down),
                ("Diagonal ↗", &mut st.borders.diag_up),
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
                        }
                    }
                });
            }
            let theme = app.session.active().map(|doc| &doc.wb.theme).cloned().unwrap_or_default();
            crate::border_preview::sample(ui, &st.borders, &theme);
        }
        "Fill" => {
            let colors = app.session.active().map(|doc| doc.wb.theme.colors).unwrap_or_default();
            ui.label(lang.tr("Background Color:"));
            if let Some(c) = crate::widgets::color_palette(ui, &colors, lang.tr("No Color")) {
                st.fill = if c == "none" {
                    Default::default()
                } else {
                    gridcraft_engine::model::Fill::solid(gridcraft_engine::model::Color::from_hex(&c).unwrap_or_default())
                };
            }
        }
        "Protection" => {
            ui.checkbox(&mut st.protection.locked, lang.tr("Locked"));
            ui.checkbox(&mut st.protection.hidden, lang.tr("Hidden"));
            ui.label(
                egui::RichText::new(
                    lang.tr("Locking cells or hiding formulas has no effect until you protect the worksheet (Review › Protect Sheet)."),
                )
                .small(),
            );
        }
        _ => {}
    }
    if let Ok(v) = gridcraft_engine::cmd::format::format_cells_style_json(&st) {
        d.values.insert("style".into(), v);
    }
    let mut open = true;
    ok_cancel(ui, confirm, &mut open);
    if *confirm && let Some(style) = d.values.get("style").cloned() {
        app.run_or_alert("home.formatCells", json!({"style": dialog_style_patch(style)}));
    }
    if !open {
        app.dialog = None;
        *confirm = true; // closes
    }
}

fn dialog_style_patch(mut style: serde_json::Value) -> serde_json::Value {
    // These effects have no controls in this dialog. Keep each selected cell's values.
    if let Some(font) = style.get_mut("font").and_then(serde_json::Value::as_object_mut) {
        for effect in ["shadow", "condense", "extend"] {
            font.remove(effect);
        }
    }
    style
}
