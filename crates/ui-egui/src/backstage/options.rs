use super::{Key, Language, Modifiers, SheetApp, Ui, dim, i18n, json, section, vec2};
use crate::controls::EditorUi as _;

/// Excel's File › Options page: General (display theme, interface language, default zoom for new
/// workbooks, default Accounting currency and its position, Show formula bar and the default column
/// width for new workbooks), Editing (Edit cells on double-click and AutoComplete) and Save (the
/// autosave checkbox toggling `app.ui.autosave`), plus Formulas (calculation mode and iterative
/// calculation) and the display options for this workbook (sheet tabs and scroll bars) when a
/// document is active. Theme, language, default zoom, currency and position
/// (`options.defaultAccounting`), formula bar, new-workbook column width, Edit cells on
/// double-click, AutoComplete and calculation changes run their commands through `run_or_alert`;
/// calculation settings are saved with the workbook.
pub(super) fn options(app: &mut SheetApp, ui: &mut Ui) {
    let lang = app.ui.language;
    section(ui, lang, "Options|General");
    general_options(app, ui, lang);
    ui.add_space(6.0);
    let mut formula_bar = app.session.prefs.formula_bar;
    if ui.check(&mut formula_bar, lang.tr("Show formula bar")).changed() {
        app.run_or_alert("view.formulaBar", json!({"on": formula_bar}));
    }
    let mut highlight_row = app.ui.highlight_active_row;
    if ui.check(&mut highlight_row, lang.tr("Highlight the active cell's row")).changed() {
        app.run_or_alert("options.highlightActiveRow", json!({"on": highlight_row}));
    }
    ui.add_space(14.0);
    new_workbook_width_option(app, ui, lang);
    ui.add_space(18.0);
    section(ui, lang, "Options|Editing");
    let mut edit_directly = app.ui.edit_directly_in_cells;
    if ui.check(&mut edit_directly, lang.tr("Edit cells on double-click")).changed() {
        app.run_or_alert("options.editDirectlyInCells", json!({"on": edit_directly}));
    }
    let mut autocomplete = app.ui.autocomplete;
    if ui.check(&mut autocomplete, lang.tr("Enable AutoComplete for cell values")).changed() {
        app.run_or_alert("options.autoComplete", json!({"on": autocomplete}));
    }
    ui.add_space(18.0);
    section(ui, lang, "Options|Save");
    let mut autosave = app.ui.autosave;
    if ui.check(&mut autosave, lang.tr("Save .xlsx workbooks automatically after every change")).changed() {
        app.toggle_autosave();
    }
    ui.add_space(18.0);
    data_conversion_options(app, ui);
    #[cfg(not(target_arch = "wasm32"))]
    agents_options(app, ui, lang);
    let Some((calc, view)) = app.session.active().map(|d| (d.wb.calc.clone(), d.wb.view)) else { return };
    ui.add_space(18.0);
    // Excel's Advanced › Display options for this workbook: saved with the workbook (#3101).
    section(ui, lang, "Display options for this workbook");
    for (on, label, id) in [
        (view.show_horizontal_scroll, "Show horizontal scroll bar", "view.showHorizontalScrollBar"),
        (view.show_vertical_scroll, "Show vertical scroll bar", "view.showVerticalScrollBar"),
        (view.show_sheet_tabs, "Show sheet tabs", "view.showSheetTabs"),
    ] {
        let mut on = on;
        if ui.check(&mut on, lang.tr(label)).changed() {
            app.run_or_alert(id, json!({"on": on}));
        }
    }
    ui.add_space(18.0);
    section(ui, lang, "Display options for this worksheet");
    let mut page_breaks = app.session.active().and_then(|d| d.wb.active().map(|s| s.show_page_breaks)).unwrap_or(false);
    if ui.check(&mut page_breaks, lang.tr("Show page breaks")).changed() {
        app.run_or_alert("view.showPageBreaks", json!({"on": page_breaks}));
    }
    ui.add_space(18.0);
    section(ui, lang, "Formulas");
    ui.caption(lang.tr("Workbook calculation"));
    calc_options(app, ui, lang, &calc);
    ui.add_space(6.0);
    dim(ui, lang.tr("Calculation settings are saved with the workbook."));
}

/// Data › Automatic Data Conversion: Excel's list, plus a digit limit for long numbers. Every
/// change runs `app.dataConversion`.
fn data_conversion_options(app: &mut SheetApp, ui: &mut Ui) {
    let lang = app.ui.language;
    section(ui, lang, "Options|Data");
    ui.label(lang.tr("Automatic data conversion"));
    ui.add_space(4.0);
    let c = app.session.prefs.data_conversion;
    let mut all = c.all();
    if ui.check(&mut all, lang.tr("Enable all default data conversions below when entering, pasting, or opening text files")).changed() {
        app.run_or_alert("app.dataConversion", json!({"all": all}));
    }
    ui.indent("data_conversion", |ui| {
        let mut zeros = c.remove_leading_zeros;
        if ui
            .check(&mut zeros, lang.tr("Remove leading zeros and convert to a number"))
            .on_hover_text(lang.tr("Off: 0123 stays text, leading zeros included."))
            .changed()
        {
            app.run_or_alert("app.dataConversion", json!({"removeLeadingZeros": zeros}));
        }
        // GridCraft's addition to Excel's list, the counterpart of the one above.
        let mut trailing = c.remove_trailing_zeros;
        if ui
            .check(&mut trailing, lang.tr("Remove trailing zeros after the decimal separator"))
            .on_hover_text(lang.tr(
                "Off: 720.0 shows and saves as 720.0, and 3.10 as 3.10 (the cell gets a 0.0 or 0.00 number format). It stays a number. Not an Excel option.",
            ))
            .changed()
        {
            app.run_or_alert("app.dataConversion", json!({"removeTrailingZeros": trailing}));
        }
        let mut keep15 = c.keep_first_15_digits;
        if ui
            .check(&mut keep15, lang.tr("Keep first 15 digits of long numbers and display in scientific notation"))
            .on_hover_text(lang.tr("Off: no number is cut short or turned into scientific notation. What General format can't show as written stays text."))
            .changed()
        {
            app.run_or_alert("app.dataConversion", json!({"keepFirst15Digits": keep15}));
        }
        if !c.keep_first_15_digits {
            let limit = c.long_number_digits;
            ui.indent("long_number_digits", |ui| {
                ui.horizontal(|ui| {
                    ui.label(lang.tr("Keep numbers with more than"));
                    let mut n = limit;
                    let hint = lang.tr("11 (default): only numbers General format shows exactly as written convert, so 12-digit codes and barcodes stay text. 12 to 15 allows scientific display, like 1.24412E+11, for numbers up to that many digits; no digit is ever lost.");
                    if ui.add(egui::DragValue::new(&mut n).range(1..=15)).on_hover_text(hint).changed() && n != limit {
                        app.run_or_alert("app.dataConversion", json!({"longNumberDigits": n}));
                    }
                    ui.label(lang.tr("digits as text"));
                });
            });
        }
        let mut e = c.digits_around_e;
        if ui
            .check(&mut e, lang.tr("Convert digits surrounding the letter \"E\" to a number in scientific notation"))
            .on_hover_text(lang.tr("Off: 1244121406E6 stays text instead of becoming 1.24412E+15."))
            .changed()
        {
            app.run_or_alert("app.dataConversion", json!({"digitsAroundE": e}));
        }
        // In the place of Excel's fourth option (continuous letters and numbers to a date), which
        // stops a conversion GridCraft never makes: this one covers every date and time.
        let mut dates = c.convert_dates;
        if ui
            .check(&mut dates, lang.tr("Convert text that looks like a date or time to a date"))
            .on_hover_text(lang.tr(
                "Off: 2.6.70, 3/4/2026 and 10:30 stay text, as written. Not an Excel option; it also covers Excel's \"Convert continuous letters and numbers to a date\" (12JAN2026 is always text in GridCraft).",
            ))
            .changed()
        {
            app.run_or_alert("app.dataConversion", json!({"convertDates": dates}));
        }
    });
    ui.add_space(6.0);
    dim(ui, lang.tr("Data conversion settings apply to every workbook; they are not saved in the file."));
}

/// Set the column width for future blank workbooks without changing open files.
fn new_workbook_width_option(app: &mut SheetApp, ui: &mut Ui, lang: Language) {
    let width = app.session.prefs.new_workbook_column_width();
    let separator = lang.ui_decimal_separator();
    let display_width = width.to_string().replace('.', &separator.to_string());
    ui.horizontal(|ui| {
        let label = ui.label(lang.tr("Default column width for new workbooks (pixels)"));
        let id = ui.make_persistent_id("backstage_new_workbook_default_width");
        let draft_id = id.with("draft");
        let edited_id = id.with("edited");
        let drawn_id = id.with("drawn");
        // A draft is only live while the field was drawn in the previous pass; egui can drop focus
        // without the field seeing it (the page closed), which would leave a stale draft behind.
        let pass = ui.ctx().cumulative_pass_nr();
        let drawn_last_pass = ui.data_mut(|d| d.get_temp::<u64>(drawn_id)).is_some_and(|p| p + 1 >= pass);
        ui.data_mut(|d| d.insert_temp(drawn_id, pass));
        if !drawn_last_pass {
            ui.data_mut(|d| {
                d.remove::<String>(draft_id);
                d.remove::<bool>(edited_id);
            });
        }
        let mut text = ui.data_mut(|d| d.get_temp::<String>(draft_id)).unwrap_or_else(|| display_width.clone());
        let response = ui.add(egui::TextEdit::singleline(&mut text).id(id).desired_width(80.0)).labelled_by(label.id);
        let edited = ui.data_mut(|d| d.get_temp::<bool>(edited_id)).unwrap_or(false) || response.changed();
        if response.lost_focus() {
            ui.data_mut(|d| {
                d.remove::<String>(draft_id);
                d.remove::<bool>(edited_id);
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) || !edited {
                return;
            }
            let trimmed = text.trim();
            let parsed = if separator == ',' && trimmed.contains('.') {
                None
            } else {
                trimmed.replace(separator, ".").parse::<f64>().ok().filter(|w| w.is_finite() && (0.0..=1800.0).contains(w))
            };
            match parsed {
                Some(w) if (w as f32) != width => {
                    app.run_or_alert("options.newWorkbookColumnWidth", json!({"width": w}));
                }
                Some(_) => {}
                None => refuse(app, ui, "Default column width must be a number from 0 to 1800 pixels."),
            }
        } else if response.has_focus() {
            ui.data_mut(|d| {
                d.insert_temp(draft_id, text);
                if edited {
                    d.insert_temp(edited_id, true);
                }
            });
        } else {
            ui.data_mut(|d| {
                d.remove::<String>(draft_id);
                d.remove::<bool>(edited_id);
            });
        }
    });
}

/// The Agents section: the shared Agents page over the saved agent settings, with the suite's
/// `AI-MCP` flag (the ArtCraft Launcher's switch decides; the page has no switch of its own).
/// A change runs `options.agents`, which saves it where `gridcraft-cli mcp` reads it.
#[cfg(not(target_arch = "wasm32"))]
fn agents_options(app: &mut SheetApp, ui: &mut Ui, lang: Language) {
    use craft_automation::agents::AgentSettings;
    use craft_automation::ui::agents::AgentsPage;
    use craft_ui::patterns::preferences::SettingsDraft;
    const PAGE: &str = "integrations";
    let Some(agents) = app.agents.as_ref().filter(|a| a.mcp_flag()) else { return };
    let (settings, status) = (agents.settings().clone(), agents.status().clone());
    ui.add_space(18.0);
    section(ui, lang, "Agents");
    let mut draft = SettingsDraft::default();
    if draft.replace(&json!({ PAGE: &settings })).is_err() {
        return;
    }
    let out = AgentsPage::new(PAGE, &mut draft, &status).mcp_flag(true).show(ui);
    if !out.changed {
        return;
    }
    let Some(next) = draft.get::<AgentSettings>(PAGE).filter(|next| *next != settings) else { return };
    app.run_or_alert(
        "options.agents",
        json!({"controlPort": next.control_port, "readRoot": next.read_root, "writeRoot": next.write_root, "whenAppClosed": next.when_app_closed}),
    );
}

/// The display theme, interface language, default zoom, default currency and currency position
/// controls of the General section.
fn general_options(app: &mut SheetApp, ui: &mut Ui, lang: Language) {
    egui::Grid::new("backstage_options_general").num_columns(2).spacing(vec2(18.0, 10.0)).show(ui, |ui| {
        let label = ui.caption(lang.tr("Display theme"));
        let mode = app.ui.theme_mode();
        let current = match mode {
            "system" => "System",
            "dark" => "Dark",
            _ => "Light",
        };
        crate::controls::Picker::new("backstage_theme")
            .width(160.0)
            .selected_text(lang.tr(current))
            .show_ui(ui, |ui| {
                for (value, label) in [("system", "System"), ("light", "Light"), ("dark", "Dark")] {
                    if ui.choice(mode == value, lang.tr(label)).clicked() {
                        app.run_or_alert("view.theme", json!({"mode": value}));
                    }
                }
            })
            .response
            .labelled_by(label.id);
        ui.end_row();
        let label = ui.caption(lang.tr("Interface language"));
        crate::controls::Picker::new("backstage_language")
            .width(160.0)
            .selected_text(lang.name())
            .show_ui(ui, |ui| {
                for l in i18n::Language::for_picker() {
                    if ui.choice(l == lang, l.name()).clicked() {
                        app.run_or_alert("app.language.set", json!({"language": l.code()}));
                    }
                }
            })
            .response
            .labelled_by(label.id);
        ui.end_row();
        #[cfg(not(target_arch = "wasm32"))]
        regional_format(app, ui, lang);
        let label = ui.caption(lang.tr("Default zoom for new workbooks"));
        let mut zoom = app.session.prefs.default_zoom.clamp(10, 400);
        if ui.add(crate::controls::number::Number::new(&mut zoom).range(10..=400).suffix("%")).labelled_by(label.id).changed() {
            app.run_or_alert("view.defaultZoom", json!({"percent": zoom}));
        }
        ui.end_row();

        let currency = app.session.prefs.default_accounting_currency.clone();
        let label = ui.caption(lang.tr("Default currency"));
        crate::controls::Picker::new("backstage_default_accounting_currency")
            .width(160.0)
            .selected_text(match currency.as_str() {
                "EUR" => "EUR (€)",
                "GBP" => "GBP (£)",
                "CHF" => "CHF",
                _ => "USD ($)",
            })
            .show_ui(ui, |ui| {
                for (code, name) in [("USD", "USD ($)"), ("EUR", "EUR (€)"), ("GBP", "GBP (£)"), ("CHF", "CHF")] {
                    if ui.choice(currency.as_str() == code, name).clicked() {
                        app.run_or_alert("options.defaultAccounting", json!({"currency": code}));
                    }
                }
            })
            .response
            .labelled_by(label.id);
        ui.end_row();

        let position = app.session.prefs.accounting_symbol_position.clone();
        let label = ui.caption(lang.tr("Currency position"));
        crate::controls::Picker::new("backstage_accounting_position")
            .width(160.0)
            .selected_text(lang.tr(match position.as_str() {
                "before" => "Before number",
                "after" => "After number",
                _ => "Automatic",
            }))
            .show_ui(ui, |ui| {
                for (value, name) in [("auto", "Automatic"), ("before", "Before number"), ("after", "After number")] {
                    if ui.choice(position.as_str() == value, lang.tr(name)).clicked() {
                        app.run_or_alert("options.defaultAccounting", json!({"position": value}));
                    }
                }
            })
            .response
            .labelled_by(label.id);
        ui.end_row();
    });
}

/// The calculation mode, and iterative calculation, of the active workbook.
fn calc_options(app: &mut SheetApp, ui: &mut Ui, lang: Language, calc: &gridcraft_engine::model::CalcSettings) {
    use gridcraft_engine::model::CalcMode;
    let mut mode = calc.mode;
    if ui.options(
        lang.tr("Calculation Options"),
        &mut mode,
        [
            (CalcMode::Automatic, lang.tr("Automatic")),
            (CalcMode::AutomaticExceptTables, lang.tr("Automatic Except for Data Tables")),
            (CalcMode::Manual, lang.tr("Manual")),
        ],
    ) {
        let id = match mode {
            CalcMode::Automatic => "automatic",
            CalcMode::AutomaticExceptTables => "automaticExceptTables",
            CalcMode::Manual => "manual",
        };
        app.run_or_alert("formulas.calculationOptions", json!({"mode": id}));
    }
    ui.add_space(4.0);
    let mut iterative = calc.iterative;
    if ui.check(&mut iterative, lang.tr("Enable iterative calculation")).changed() {
        app.run_or_alert("formulas.calculationOptions", json!({"iterative": iterative}));
    }
    // Maximum Iterations and Maximum Change apply only while iteration is on, as in Excel.
    iteration_options(app, ui, lang, calc, iterative);
    // TODO: add "Set precision as displayed" here once `formulas.calculationOptions` takes
    // `precisionAsDisplayed` (PR #1366); the model already stores it.
}

/// Maximum Iterations and Maximum Change, live only while iterative calculation is on.
fn iteration_options(app: &mut SheetApp, ui: &mut Ui, lang: Language, calc: &gridcraft_engine::model::CalcSettings, iterative: bool) {
    ui.add_enabled_ui(iterative, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            egui::Grid::new("backstage_options_iteration").num_columns(2).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
                let label = ui.caption(lang.tr("Maximum Iterations:"));
                let id = ui.make_persistent_id("backstage_max_iterations");
                // Text left in the field when iteration is switched off (it loses focus) is dropped.
                let committed = crate::widgets::committed_text(ui, id, &calc.max_iterations.to_string(), Some(80.0));
                if let Some(response) = ui.ctx().read_response(id) {
                    response.labelled_by(label.id);
                }
                if let Some(text) = committed.filter(|_| iterative) {
                    match parse_max_iterations(&text) {
                        Some(n) if n != calc.max_iterations => {
                            app.run_or_alert("formulas.calculationOptions", json!({"maxIterations": n}));
                        }
                        Some(_) => {}
                        None => refuse(app, ui, "Maximum Iterations must be a whole number from 1 to 32767."),
                    }
                }
                ui.end_row();
                let label = ui.caption(lang.tr("Maximum Change:"));
                let id = ui.make_persistent_id("backstage_max_change");
                let committed = crate::widgets::committed_text(ui, id, &calc.max_change.to_string(), Some(80.0));
                if let Some(response) = ui.ctx().read_response(id) {
                    response.labelled_by(label.id);
                }
                if let Some(text) = committed.filter(|_| iterative) {
                    match parse_max_change(&text, lang.formula_locale()) {
                        Some(d) if d != calc.max_change => {
                            app.run_or_alert("formulas.calculationOptions", json!({"maxChange": d}));
                        }
                        Some(_) => {}
                        None => refuse(app, ui, "Maximum Change must be a number of 0 or more."),
                    }
                }
                ui.end_row();
            });
        });
    });
}

/// Refuses a typed setting with a message, leaving the workbook as it was. The Enter that
/// committed the field is consumed so it doesn't also dismiss the message box in this frame.
fn refuse(app: &mut SheetApp, ui: &mut Ui, text: &str) {
    ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    app.message = Some(("GridCraft".into(), app.ui.language.tr(text).into()));
}

/// Maximum Iterations as typed: a whole number from 1 to 32767, or `None` (Excel refuses others).
fn parse_max_iterations(text: &str) -> Option<u32> {
    let n = text.trim().parse::<u32>().ok()?;
    (1..=gridcraft_engine::model::CalcSettings::MAX_ITERATIONS).contains(&n).then_some(n)
}

/// Maximum Change as typed: a finite number of 0 or more, or `None`. The interface's decimal
/// separator is accepted as well as a dot.
fn parse_max_change(text: &str, locale: gridcraft_engine::formula::FormulaLocale) -> Option<f64> {
    let d = text.trim().replace(locale.decimal_separator(), ".").parse::<f64>().ok()?;
    (d.is_finite() && d >= 0.0).then_some(d)
}

/// The platform the app was built for, e.g. "macOS (aarch64)"; the web build reports "Web".
pub(super) fn platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        "freebsd" => "FreeBSD",
        "openbsd" => "OpenBSD",
        "netbsd" => "NetBSD",
        _ if cfg!(target_arch = "wasm32") => return "Web".into(),
        other => other,
    };
    format!("{os} ({})", std::env::consts::ARCH)
}

/// The application format can follow the system or choose a separate region, without changing
/// the interface language. Only the choice is stored; System reads this machine at startup.
#[cfg(not(target_arch = "wasm32"))]
fn regional_format(app: &mut SheetApp, ui: &mut Ui, lang: Language) {
    use gridcraft_engine::core::region;
    let label = ui.caption(lang.tr("Regional format"));
    let current = app.session.region_choice().to_owned();
    let system = lang.tr("System");
    let selected = region::find(&current).map_or_else(|| system.to_owned(), |r| format!("{} ({})", r.name, r.tag));
    crate::controls::Picker::new("backstage_region")
        .width(160.0)
        .selected_text(selected)
        .show_ui(ui, |ui| {
            if ui.choice(current == "auto", system).clicked() {
                app.run_or_alert("app.region", json!({"region": "auto"}));
            }
            for r in region::all() {
                if ui.choice(current == r.tag, format!("{} ({})", r.name, r.tag)).clicked() {
                    app.run_or_alert("app.region", json!({"region": r.tag}));
                }
            }
        })
        .response
        .labelled_by(label.id);
    ui.end_row();
}
