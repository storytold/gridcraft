use super::show::ok_cancel;
use super::{Dialog, SheetApp, json, theme};
use crate::controls::EditorUi as _;

const NUMBER_CATEGORIES: [&str; 11] =
    ["General", "Number", "Currency", "Accounting", "Short Date", "Long Date", "Time", "Percentage", "Fraction", "Scientific", "Text"];

fn category_code(name: &str, prefs: &gridcraft_engine::Prefs) -> String {
    if name == "Accounting" {
        gridcraft_engine::cmd::format::preferred_accounting_format(prefs)
    } else {
        gridcraft_engine::cmd::format::format_code_for(name).to_string()
    }
}

fn matching_category(code: &str, prefs: &gridcraft_engine::Prefs) -> Option<usize> {
    NUMBER_CATEGORIES.iter().position(|&name| {
        let c = category_code(name, prefs);
        // Any accounting-style code counts as Accounting, as in the ribbon's Number Format
        // box, so a cell formatted before the default currency changed stays highlighted.
        code == c
            || (name == "Accounting" && gridcraft_engine::display::number_format(code).kind() == gridcraft_engine::numfmt::FormatKind::Accounting)
    })
}

/// Dialog values: the outer sides clicked on the Border tab, and whether None was.
const EDITED_EDGES: &str = "editedEdges";
const CLEAR_BORDERS: &str = "clearBorders";
const EDGES: [&str; 4] = ["top", "bottom", "left", "right"];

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
            if ui.choice(d.tab == tab, lang.tr(key)).clicked() {
                d.tab = tab.to_string();
            }
        }
    });
    ui.rule();
    let mut st: gridcraft_engine::model::Style = d.values.get("style").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    let sample = app.session.active().and_then(|doc| doc.wb.active().map(|s| s.value(doc.selection.active))).unwrap_or_default();
    match d.tab.as_str() {
        "Number" => {
            let mut code = st.num_fmt.as_str().to_string();
            let mut number_format_edited = false;
            let prev_code_id = ui.make_persistent_id("format_cells_prev_code");
            let prev_code = ui.data(|data| data.get_temp::<String>(prev_code_id));
            let selected_idx = matching_category(&code, &app.session.prefs);
            if (!d.focus_initialized || prev_code.as_deref() != Some(code.as_str()))
                && let Some(i) = selected_idx
            {
                d.list_index = i;
            }
            d.focus_initialized = true;
            ui.columns(2, |cols| {
                let category_label = lang.tr("Category:");
                cols[0].caption(egui::RichText::new(category_label).strong());
                {
                    use craft_behavior::{Selection, keyed};
                    use craft_ui::contract::{Bind, Props as _, SelectMode, ShowCollection as _, Sizing};
                    use craft_ui::list::{List, ListRow};

                    let mut selected = selected_idx.map_or_else(Selection::default, Selection::single);
                    let mut lead = Some(d.list_index.min(NUMBER_CATEGORIES.len() - 1));
                    let rows: Vec<usize> = (0..NUMBER_CATEGORIES.len()).collect();
                    let source = keyed(&rows, |&i| i);
                    let out = cols[0]
                        .push_id("format-cells-categories-list", |ui| {
                            List::new(category_label)
                                .id(ui.make_persistent_id("format_cells_categories"))
                                .listbox()
                                .select(SelectMode::Single)
                                .primary_picks(true)
                                .sizing(Sizing::FillWidth)
                                .max_rows(11)
                                .selection(Bind::bound(&mut selected))
                                .keyboard_lead(Bind::bound(&mut lead))
                                .show_items(ui, &source, &mut |&i, _| ListRow::new(lang.tr(NUMBER_CATEGORIES[i]).to_owned()).option())
                        })
                        .inner;
                    let list = crate::controls::resolve_dialog_list(cols[0].ctx(), &selected, out, false);
                    if let Some(i) = list.keyboard_lead {
                        d.list_index = i;
                    }
                    if let Some(i) = list.chosen {
                        d.list_index = i;
                        code = category_code(NUMBER_CATEGORIES[i], &app.session.prefs);
                        number_format_edited = true;
                    }
                    if list.confirm {
                        *confirm = true;
                    }
                }
                cols[1].caption(egui::RichText::new(lang.tr("Sample")).strong());
                let preview = app.session.active().map(|doc| gridcraft_engine::display::format(&sample, &code, &doc.wb).text).unwrap_or_default();
                cols[1].add(egui::Label::new(egui::RichText::new(preview).font(theme::ui_font(15.0))).selectable(true));
                cols[1].add_space(8.0);
                let label = cols[1].caption(lang.tr("Type (custom format code):"));
                let width = cols[1].available_width();
                let mut right_edited = cols[1].add(crate::controls::Input::new(&mut code).desired_width(width)).labelled_by(label.id).changed();
                egui::ScrollArea::vertical().id_salt("format_cells_number_presets").max_height(170.0).auto_shrink([false, true]).show(
                    &mut cols[1],
                    |ui| {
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
                            let resp = ui.compact_action(c);
                            let entered = crate::controls::pass_enter_to_dialog(ui.ctx(), resp.id);
                            if resp.gained_focus() {
                                resp.scroll_to_me(None);
                            }
                            if resp.clicked() || entered {
                                code = c.to_string();
                                right_edited = true;
                            }
                        }
                    },
                );
                if right_edited {
                    number_format_edited = true;
                    if let Some(i) = matching_category(&code, &app.session.prefs) {
                        d.list_index = i;
                    }
                }
            });
            ui.data_mut(|data| data.insert_temp(prev_code_id, code.clone()));
            if number_format_edited {
                st.num_fmt = gridcraft_engine::model::NumFmt::new(&code);
            }
        }
        "Alignment" => {
            use gridcraft_engine::model::{HAlign, ReadingOrder, VAlign};
            ui.caption(egui::RichText::new(lang.tr("Horizontal")).strong());
            ui.horizontal_wrapped(|ui| {
                ui.options(
                    lang.tr("Horizontal"),
                    &mut st.align.h,
                    [
                        (HAlign::General, "General"),
                        (HAlign::Left, "Left"),
                        (HAlign::Center, "Center"),
                        (HAlign::Right, "Right"),
                        (HAlign::Fill, "Fill"),
                        (HAlign::Justify, "Justify"),
                        (HAlign::CenterAcross, "Center Across Selection"),
                        (HAlign::Distributed, "Distributed"),
                    ]
                    .map(|(value, name)| (value, lang.tr(name))),
                );
            });
            ui.caption(egui::RichText::new(lang.tr("Vertical")).strong());
            ui.horizontal_wrapped(|ui| {
                ui.options(
                    lang.tr("Vertical"),
                    &mut st.align.v,
                    [
                        (VAlign::Top, "Top"),
                        (VAlign::Center, "Center"),
                        (VAlign::Bottom, "Bottom"),
                        (VAlign::Justify, "Justify"),
                        (VAlign::Distributed, "Distributed"),
                    ]
                    .map(|(value, name)| (value, lang.tr(name))),
                );
            });
            ui.caption(egui::RichText::new(lang.tr("Reading direction")).strong());
            ui.horizontal_wrapped(|ui| {
                let mut direction = st.align.reading_order.unwrap_or_default();
                if ui.options_activated(
                    lang.tr("Reading direction"),
                    &mut direction,
                    [(ReadingOrder::Context, "Context"), (ReadingOrder::LeftToRight, "Left to right"), (ReadingOrder::RightToLeft, "Right to left")]
                        .map(|(value, name)| (value, lang.tr(name))),
                ) {
                    st.align.reading_order = Some(direction);
                }
            });
            let mut indent = st.align.indent as f32;
            crate::controls::number::slider(ui, &mut indent, 0.0..=15.0, 1.0, lang.tr("Indent"));
            st.align.indent = indent as u8;
            let mut rot = if st.align.rotation == 255 { 0.0 } else { st.align.rotation as f32 };
            crate::controls::number::slider(ui, &mut rot, -90.0..=90.0, 1.0, lang.tr("Orientation (degrees)"));
            st.align.rotation = rot as i16;
            ui.check(&mut st.align.wrap, lang.tr("Wrap text"));
            ui.check(&mut st.align.shrink, lang.tr("Shrink to fit"));
        }
        "Font" => {
            crate::controls::Picker::from_label(lang.tr("Font")).selected_text(st.font.name.clone()).show_ui(ui, |ui| {
                for f in crate::fonts::families() {
                    ui.choose(&mut st.font.name, f.clone(), f.clone());
                }
            });
            crate::controls::number::slider(ui, &mut st.font.size, 6.0..=72.0, 0.5, lang.tr("Size"));
            ui.horizontal(|ui| {
                ui.check(&mut st.font.bold, lang.tr("Bold"));
                ui.check(&mut st.font.italic, lang.tr("Italic"));
                ui.check(&mut st.font.strike, lang.tr("Strikethrough"));
            });
            use gridcraft_engine::model::{Underline, VertAlign};
            ui.horizontal(|ui| {
                ui.options(
                    lang.tr("Underline"),
                    &mut st.font.underline,
                    [
                        (Underline::None, "None"),
                        (Underline::Single, "Single"),
                        (Underline::Double, "Double"),
                        (Underline::SingleAccounting, "Single Accounting"),
                        (Underline::DoubleAccounting, "Double Accounting"),
                    ]
                    .map(|(value, name)| (value, lang.tr(name))),
                );
            });
            ui.horizontal(|ui| {
                ui.options(
                    lang.tr("Position"),
                    &mut st.font.vert,
                    [
                        (VertAlign::Baseline, lang.tr("Normal")),
                        (VertAlign::Superscript, lang.tr("Superscript")),
                        (VertAlign::Subscript, lang.tr("Subscript")),
                    ],
                );
            });
            ui.caption(lang.tr("Color:"));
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
                let none = ui.action(lang.tr("None"));
                let none_entered = crate::controls::pass_enter_to_dialog(ui.ctx(), none.id);
                if none.clicked() || none_entered {
                    st.borders = Default::default();
                    d.values.insert(CLEAR_BORDERS.into(), json!(true));
                    d.values.remove(EDITED_EDGES);
                }
                let outline = ui.action(lang.tr("Outline"));
                let outline_entered = crate::controls::pass_enter_to_dialog(ui.ctx(), outline.id);
                if outline.clicked() || outline_entered {
                    st.borders.top = line;
                    st.borders.bottom = line;
                    st.borders.left = line;
                    st.borders.right = line;
                    d.values.insert(EDITED_EDGES.into(), json!(EDGES));
                }
            });
            for (n, edge, slot) in [
                ("Top", Some("top"), &mut st.borders.top),
                ("Bottom", Some("bottom"), &mut st.borders.bottom),
                ("Left", Some("left"), &mut st.borders.left),
                ("Right", Some("right"), &mut st.borders.right),
                ("Diagonal ↘", None, &mut st.borders.diag_down),
                ("Diagonal ↗", None, &mut st.borders.diag_up),
            ] {
                let n = lang.tr(n);
                ui.horizontal(|ui| {
                    ui.caption(format!("{n}:"));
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
                        let response = ui.choice(slot.style == s, label);
                        let entered = crate::controls::pass_enter_to_dialog(ui.ctx(), response.id);
                        if response.clicked() || entered {
                            slot.style = s;
                            if let Some(edge) = edge
                                && let Some(edited) = d.values.entry(EDITED_EDGES).or_insert_with(|| json!([])).as_array_mut()
                            {
                                edited.push(json!(edge));
                            }
                        }
                        let selected = slot.style == s;
                        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, format!("{n} {label}")));
                    }
                });
            }
            let theme = app.session.active().map(|doc| &doc.wb.theme).cloned().unwrap_or_default();
            crate::border_preview::sample(ui, &st.borders, &theme);
        }
        "Fill" => {
            let colors = app.session.active().map(|doc| doc.wb.theme.colors).unwrap_or_default();
            ui.caption(lang.tr("Background Color:"));
            if let Some(c) = crate::widgets::color_palette(ui, &colors, lang.tr("No Color")) {
                st.fill = if c == "none" {
                    Default::default()
                } else {
                    gridcraft_engine::model::Fill::solid(gridcraft_engine::model::Color::from_hex(&c).unwrap_or_default())
                };
            }
        }
        "Protection" => {
            ui.check(&mut st.protection.locked, lang.tr("Locked"));
            ui.check(&mut st.protection.hidden, lang.tr("Hidden"));
            ui.caption(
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
        let mut params = json!({"style": dialog_style_patch(style)});
        split_edges(app, d, &mut params);
        app.run_or_alert("home.formatCells", params);
    }
    if !open {
        app.dialog = None;
        *confirm = true; // closes
    }
}

/// The top, bottom, left and right lines belong to the selection's outline, not to each cell: moves
/// the ones the user changed from the style to `edges`. The others are only what the active cell
/// had, so they are dropped, unless None cleared the lines of every cell.
fn split_edges(app: &SheetApp, d: &Dialog, params: &mut serde_json::Value) {
    let Some(borders) = params.pointer_mut("/style/borders").and_then(serde_json::Value::as_object_mut) else { return };
    let before = app.session.active().and_then(|doc| {
        let cell = doc.wb.active()?.style_id(doc.selection.active);
        serde_json::to_value(doc.wb.styles.get(cell).borders).ok()
    });
    let clicked = d.values.get(EDITED_EDGES).and_then(serde_json::Value::as_array);
    let cleared = d.values.contains_key(CLEAR_BORDERS);
    let mut edges = serde_json::Map::new();
    for side in EDGES {
        let Some(line) = borders.remove(side) else { continue };
        if cleared {
            borders.insert(side.into(), json!(gridcraft_engine::model::BorderLine::default()));
        }
        // A side can also be set through the control channel, without a click.
        if clicked.is_some_and(|c| c.iter().any(|v| v == side)) || before.as_ref().is_none_or(|b| b[side] != line) {
            edges.insert(side.into(), line);
        }
    }
    if !edges.is_empty() {
        params["edges"] = edges.into();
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
