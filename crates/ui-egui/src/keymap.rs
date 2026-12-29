//! Excel keyboard shortcuts beyond the plain Ctrl/Cmd letters in [`crate::ribbon::shortcut`]:
//! number-format and border combinations, F-keys, Alt/Option combinations and the Excel for Mac
//! variants. Every entry maps to an existing command or dialog. `docs/ui-parity.md` holds the
//! audit against Microsoft's published Windows and Mac shortcut lists.

use egui::{Key, Modifiers};
use gridcraft_engine::core::{CellRef, RangeRef};
use gridcraft_engine::model::Sheet;
use serde_json::{Value as Json, json};

use crate::SheetApp;
use crate::grid::Geo;

/// What a shortcut does.
#[derive(Clone, Debug, PartialEq)]
pub enum Shortcut {
    /// Run a command with these parameters.
    Run(&'static str, Json),
    /// Open a dialog.
    Dialog(&'static str, Json),
    /// Start editing with the current date or time (Ctrl+; and Ctrl+Shift+;).
    Date,
    Time,
    /// Ctrl+' / Ctrl+Shift+": the formula / value of the cell above, ready to edit.
    FormulaAbove,
    ValueAbove,
    /// Extend the selection to A1, to the last used cell, or to the start of the row.
    ExtendToStart,
    ExtendToEnd,
    ExtendToRowStart,
    /// Alt+Page Down / Alt+Page Up: one screen right / left.
    ScreenRight,
    ScreenLeft,
    /// Excel for Mac Control+U: edit the active cell (like F2).
    Edit,
    /// Shift+F10: the cell context menu.
    ContextMenu,
    /// Alt+Down: the active cell's drop-down list.
    DropDown,
    /// Ctrl+Alt+= / Ctrl+Alt+-: zoom in / out.
    Zoom(i32),
    /// Ctrl+Alt+Shift+P: edit the active cell as Python code (Python mode).
    PythonMode,
    /// Excel for Mac Control+Q: Quick Analysis (Windows Ctrl+Q is in `ribbon::shortcut`).
    QuickAnalysis,
}

fn run(id: &'static str) -> Shortcut {
    Shortcut::Run(id, json!({}))
}

fn number_format(code: &str) -> Shortcut {
    Shortcut::Run("home.numberFormat", json!({"code": code}))
}

fn borders(preset: &str) -> Shortcut {
    Shortcut::Run("home.borders", json!({"preset": preset}))
}

/// Navigation keys go by the logical key: with Num Lock off the numpad's arrows and Page Down
/// report the digit keys (Num6, Num3) as their physical keys.
fn is_navigation(key: Key) -> bool {
    use Key::*;
    matches!(key, ArrowLeft | ArrowRight | ArrowUp | ArrowDown | PageUp | PageDown | Home | End | Insert | Delete)
}

/// The US key and Shift state a symbol or digit key press stands for in the English shortcuts.
/// Digits go by position (Ctrl+Shift+4 is the currency format wherever `$` is). Punctuation keys
/// go by the character the layout types, as Excel does: Shift+, types `;` on a Croatian or German
/// keyboard, so Ctrl+Shift+, is Ctrl+; (today's date) there, and a lone `+` is the US Shift+=.
/// A character egui has no key for (`č`, `ö`, `<`) arrives as the key's position, which stands
/// in. `None` for every other key (letters, navigation, function keys).
pub fn us_key(key: Key, physical: Option<Key>, shift: bool) -> Option<(Key, bool)> {
    use Key::*;
    if is_navigation(key) {
        return None;
    }
    let at = physical?;
    let symbol =
        |k: Key| matches!(k, Backtick | Minus | Equals | OpenBracket | CloseBracket | Backslash | Semicolon | Quote | Comma | Period | Slash);
    match at {
        Num0 | Num1 | Num2 | Num3 | Num4 | Num5 | Num6 | Num7 | Num8 | Num9 => Some((at, shift)),
        _ if symbol(at) => Some(match key {
            // Characters a US keyboard types with Shift.
            Colon => (Semicolon, true),
            Plus => (Equals, true),
            Questionmark => (Slash, true),
            Pipe => (Backslash, true),
            OpenCurlyBracket => (OpenBracket, true),
            CloseCurlyBracket => (CloseBracket, true),
            // An unshifted US character, typed here with or without Shift.
            _ if key != at && symbol(key) => (key, false),
            _ => (key, shift),
        }),
        _ => None,
    }
}

/// The shortcut for a key press in the grid, if any. `physical` is the key's position on a US
/// layout: digits and letters go by it, punctuation by the character typed ([`us_key`]). `mac`
/// selects the Excel for Mac variants where they differ. Navigation keys go by the logical key.
pub fn lookup(key: Key, physical: Option<Key>, m: Modifiers, mac: bool) -> Option<Shortcut> {
    let (key, shift) = match us_key(key, physical, m.shift) {
        Some(us) => us,
        None if is_navigation(key) => (key, m.shift),
        None => (physical.unwrap_or(key), m.shift),
    };
    let ctx = LookupContext {
        key,
        modifiers: m,
        ctrl: m.ctrl && !m.alt,
        cmd: m.command && !m.alt,
        alt: m.alt && !m.ctrl && !m.command,
        ctrl_alt: m.alt && (m.ctrl || m.command),
        plain: !m.ctrl && !m.command && !m.alt,
        shift,
        mac,
    };
    lookup_number_formats(ctx)
        .or_else(|| lookup_control_shortcuts(ctx))
        .or_else(|| lookup_windows_shortcuts(ctx))
        .or_else(|| lookup_platform_letters(ctx))
        .or_else(|| lookup_selection_shortcuts(ctx))
        .or_else(|| lookup_control_alt_shortcuts(ctx))
        .or_else(|| lookup_alt_shortcuts(ctx))
        .or_else(|| lookup_function_shortcuts(ctx))
}

#[derive(Clone, Copy)]
struct LookupContext {
    key: Key,
    modifiers: Modifiers,
    ctrl: bool,
    cmd: bool,
    alt: bool,
    ctrl_alt: bool,
    plain: bool,
    shift: bool,
    mac: bool,
}

fn lookup_number_formats(ctx: LookupContext) -> Option<Shortcut> {
    use Key::*;
    let LookupContext { key: k, ctrl, cmd, alt, ctrl_alt, plain, shift: s, mac, .. } = ctx;
    let _ = (ctrl, cmd, alt, ctrl_alt, plain, s, mac);
    let m = ctx.modifiers;
    let _ = m;
    Some(match k {
        // Ctrl+Shift+~ ! @ # $ % ^ & _ : number formats and borders (Windows and Mac).
        Backtick if ctrl && s => Shortcut::Run("home.numberFormat", json!({"format": "General"})),
        Num1 if ctrl && s => number_format("#,##0.00"),
        Num2 if ctrl && s => number_format("h:mm AM/PM"),
        Num3 if ctrl && s => number_format("d-mmm-yy"),
        Num4 if ctrl && s => number_format("$#,##0.00_);($#,##0.00)"),
        Num5 if ctrl && s => number_format("0%"),
        Num6 if ctrl && s => number_format("0.00E+00"),
        Num7 if ctrl && s => borders("outside"),
        Minus if ctrl && s => borders("none"),
        Num8 if ctrl && s => run("selection.currentRegion"),
        // Ctrl+. (Control on a Mac too): Next Corner of Selection.
        Period if ctrl && !s => run("selection.nextCorner"),
        Semicolon if ctrl && s => Shortcut::Time,
        Quote if ctrl && s => Shortcut::ValueAbove,
        Quote if ctrl => Shortcut::FormulaAbove,
        // Ctrl+[ / Ctrl+] (Excel): select precedent / dependent cells; Shift walks every level.
        OpenBracket if ctrl && !s => run("formulas.selectPrecedents"),
        OpenBracket if ctrl => Shortcut::Run("formulas.selectPrecedents", json!({"all": true})),
        CloseBracket if ctrl && !s => run("formulas.selectDependents"),
        CloseBracket if ctrl => Shortcut::Run("formulas.selectDependents", json!({"all": true})),
        _ => return None,
    })
}

fn lookup_control_shortcuts(ctx: LookupContext) -> Option<Shortcut> {
    use Key::*;
    let LookupContext { key: k, ctrl, cmd, alt, ctrl_alt, plain, shift: s, mac, .. } = ctx;
    let _ = (ctrl, cmd, alt, ctrl_alt, plain, s, mac);
    let m = ctx.modifiers;
    let _ = m;
    Some(match k {
        // Windows Ctrl+; is in `ribbon::shortcut`; Excel for Mac uses Control+; and Command+;.
        Semicolon if mac && ctrl => Shortcut::Date,
        Semicolon if mac && cmd && !s => Shortcut::Time,
        // Control+Q only: Command+Q is the native Quit item.
        Q if mac && ctrl && !m.command && !s => Shortcut::QuickAnalysis,
        _ => return None,
    })
}

fn lookup_windows_shortcuts(ctx: LookupContext) -> Option<Shortcut> {
    use Key::*;
    let LookupContext { key: k, ctrl, cmd, alt, ctrl_alt, plain, shift: s, mac, .. } = ctx;
    let _ = (ctrl, cmd, alt, ctrl_alt, plain, s, mac);
    let m = ctx.modifiers;
    let _ = m;
    Some(match k {
        // Ctrl+2..5 (Windows).
        Num2 if ctrl && !mac => run("home.bold"),
        Num3 if ctrl && !mac => run("home.italic"),
        Num4 if ctrl && !mac => run("home.underline"),
        Num5 if ctrl && !mac => run("home.strikethrough"),
        // Ctrl+6 hides and shows objects (Windows, and Control+6 in Excel for Mac).
        Num6 if ctrl && !s => run("view.showObjects"),
        _ => return None,
    })
}

fn lookup_platform_letters(ctx: LookupContext) -> Option<Shortcut> {
    use Key::*;
    let LookupContext { key: k, ctrl, cmd, alt, ctrl_alt, plain, shift: s, mac, .. } = ctx;
    let _ = (ctrl, cmd, alt, ctrl_alt, plain, s, mac);
    let m = ctx.modifiers;
    let _ = m;
    Some(match k {
        // Letters that differ between Windows and Mac.
        L if (cmd || ctrl) && s => run("data.filter"),
        L if cmd && mac => run("home.alignLeft"),
        L if ctrl && mac => Shortcut::Dialog("defineName", json!({})),
        // Ctrl+Shift+U (Control+Shift+U in Excel for Mac) expands or collapses the formula bar.
        U if ctrl && s => run("view.expandFormulaBar"),
        U if ctrl && mac && !s => Shortcut::Edit,
        L if cmd => run("insert.table"),
        E if cmd && mac && !s => run("home.alignCenter"),
        E if ctrl && mac && !s => run("edit.flashFill"),
        F if cmd && s && !mac => Shortcut::Dialog("formatCells", json!({"tab": "Font"})),
        G if cmd && s && !mac => Shortcut::Dialog("statistics", json!({})),
        H if cmd && s && mac => Shortcut::Dialog("find", json!({"replace": true})),
        R if cmd && s && mac => Shortcut::Dialog("sort", json!({})),
        K if cmd && s && mac => run("data.group"),
        J if cmd && s && mac => run("data.ungroup"),
        P if cmd && !s => run("file.print"),
        Period if cmd && s => run("home.increaseFontSize"),
        Comma if cmd && s => run("home.decreaseFontSize"),
        Space if cmd && s => run("edit.selectAll"),
        _ => return None,
    })
}

fn lookup_selection_shortcuts(ctx: LookupContext) -> Option<Shortcut> {
    use Key::*;
    let LookupContext { key: k, ctrl, cmd, alt, ctrl_alt, plain, shift: s, mac, .. } = ctx;
    let _ = (ctrl, cmd, alt, ctrl_alt, plain, s, mac);
    let m = ctx.modifiers;
    let _ = m;
    Some(match k {
        // Shift+Space selects the row; Ctrl+Space (Windows) / Control+Space (Excel for Mac) the
        // column. Cmd+Space stays free: it is the macOS Spotlight shortcut.
        Space if plain && s => run("selection.row"),
        Space if !mac && cmd && !s => run("selection.column"),
        Space if mac && ctrl && !m.command && !s => run("selection.column"),
        Home if cmd && s => Shortcut::ExtendToStart,
        End if cmd && s => Shortcut::ExtendToEnd,
        Home if plain && s => Shortcut::ExtendToRowStart,
        _ => return None,
    })
}

fn lookup_control_alt_shortcuts(ctx: LookupContext) -> Option<Shortcut> {
    use Key::*;
    let LookupContext { key: k, ctrl, cmd, alt, ctrl_alt, plain, shift: s, mac, .. } = ctx;
    let _ = (ctrl, cmd, alt, ctrl_alt, plain, s, mac);
    let m = ctx.modifiers;
    let _ = m;
    Some(match k {
        // Ctrl+Alt / Cmd+Option combinations.
        V if ctrl_alt || (mac && m.ctrl && m.command) => Shortcut::Dialog("pasteSpecial", json!({})),
        Equals | Plus if ctrl_alt => Shortcut::Zoom(10),
        Minus if ctrl_alt && !mac => Shortcut::Zoom(-10),
        F9 if ctrl_alt => run("formulas.calculateNow"),
        // Python in cells (Cmd+Option on macOS too).
        P if ctrl_alt && s => Shortcut::PythonMode,
        R if ctrl_alt && mac => run("view.collapseRibbon"),
        Num0 if ctrl_alt && mac => borders("outside"),
        Minus if ctrl_alt && mac => borders("none"),
        ArrowLeft if ctrl_alt && mac => borders("left"),
        ArrowRight if ctrl_alt && mac => borders("right"),
        ArrowUp if ctrl_alt && mac => borders("top"),
        ArrowDown if ctrl_alt && mac => borders("bottom"),
        _ => return None,
    })
}

fn lookup_alt_shortcuts(ctx: LookupContext) -> Option<Shortcut> {
    use Key::*;
    let LookupContext { key: k, ctrl, cmd, alt, ctrl_alt, plain, shift: s, mac, .. } = ctx;
    let _ = (ctrl, cmd, alt, ctrl_alt, plain, s, mac);
    let m = ctx.modifiers;
    let _ = m;
    Some(match k {
        // Alt / Option alone.
        Equals if alt && !s && !mac => run("formulas.autoSum"),
        ArrowDown if alt && !s => Shortcut::DropDown,
        PageDown if alt => Shortcut::ScreenRight,
        PageUp if alt => Shortcut::ScreenLeft,
        ArrowRight if alt && s && !mac => run("data.group"),
        ArrowLeft if alt && s && !mac => run("data.ungroup"),
        ArrowRight if alt && !s && mac => run("sheet.next"),
        ArrowLeft if alt && !s && mac => run("sheet.previous"),
        F1 if alt && s => run("home.insertSheet"),
        F1 if alt => run("insert.chart"),
        F10 if alt && s => Shortcut::Dialog("errorChecking", json!({})),
        _ => return None,
    })
}

fn lookup_function_shortcuts(ctx: LookupContext) -> Option<Shortcut> {
    use Key::*;
    let LookupContext { key: k, ctrl, cmd, alt, ctrl_alt, plain, shift: s, mac, .. } = ctx;
    let _ = (ctrl, cmd, alt, ctrl_alt, plain, s, mac);
    let m = ctx.modifiers;
    let _ = m;
    Some(match k {
        // Function keys.
        F1 if cmd && !s => run("view.collapseRibbon"),
        F2 if (cmd || ctrl) && s => Shortcut::Dialog("comment", json!({"threaded": true})),
        F2 if plain && s => Shortcut::Dialog("comment", json!({"threaded": false})),
        F3 if cmd && s => run("formulas.createFromSelection"),
        F3 if cmd && mac => Shortcut::Dialog("defineName", json!({})),
        F3 if cmd => Shortcut::Dialog("nameManager", json!({})),
        F3 if plain && s => Shortcut::Dialog("insertFunction", json!({})),
        F3 if plain => Shortcut::Dialog("pasteName", json!({"shortcut": true})),
        F4 if cmd && !s => run("file.close"),
        F5 if plain && s => Shortcut::Dialog("find", json!({})),
        F5 if plain => Shortcut::Dialog("goTo", json!({})),
        F7 if plain && !s => Shortcut::Dialog("spelling", json!({})),
        F9 if plain && s => run("formulas.calculateSheet"),
        F10 if plain && s => Shortcut::ContextMenu,
        F11 if plain && s => run("home.insertSheet"),
        F12 if plain && !s => run("file.saveAs"),
        _ => return None,
    })
}

/// AltGr arrives as Ctrl+Alt on Windows: a key that also typed a character (AltGr+= is `~` on a German
/// layout; a user-defined Ctrl+Alt+A hotkey may type `ä`) is text, not a shortcut.
pub(crate) fn altgr_text(ctx: &egui::Context, m: Modifiers, mac: bool) -> bool {
    !mac && m.alt && m.ctrl && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(_))))
}

fn chart_selection_elements(chart: &gridcraft_engine::model::Chart) -> Vec<crate::chartview::ChartElement> {
    use crate::chartview::ChartElement;
    use gridcraft_engine::model::LegendPos;
    let mut elements = vec![ChartElement::ChartArea, ChartElement::PlotArea];
    // The renderer names an unnamed series `Series<n>`, so keyboard cycling must offer the same
    // title the chart draws as the combo does; the raw name is empty in that case.
    let names = crate::chart_tools::fallback_series_names(chart);
    if crate::chart_tools::title_is_rendered(chart, &names) {
        elements.push(ChartElement::Title);
    }
    if crate::chart_tools::axes_rendered(chart.kind) {
        elements.extend([ChartElement::XAxis, ChartElement::YAxis]);
        if crate::chart_tools::axis_titles_rendered(chart.kind) {
            if chart.x_title.as_deref().is_some_and(|title| !title.trim().is_empty()) {
                elements.push(ChartElement::XAxisTitle);
            }
            if chart.y_title.as_deref().is_some_and(|title| !title.trim().is_empty()) {
                elements.push(ChartElement::YAxisTitle);
            }
        }
        if chart.gridlines || chart.format.vertical_gridlines {
            elements.push(ChartElement::Gridlines);
        }
    }
    if chart.legend != LegendPos::None {
        elements.push(ChartElement::Legend);
    }
    if chart.data_labels {
        elements.push(ChartElement::DataLabels);
    }
    if chart.series.iter().any(|series| {
        series.trendlines.iter().any(|trend| {
            (trend.display_equation || trend.display_r_squared) && !matches!(trend.kind, gridcraft_engine::model::TrendlineKind::MovingAverage(_))
        })
    }) {
        elements.push(ChartElement::TrendlineText);
    }
    elements.extend((0..chart.series.len()).map(ChartElement::Series));
    elements
}

/// The pane's Current Selection combo for chart `id`, while the pane is drawing it.
///
/// The pane stores the widget together with the frame that drew it: egui keeps temp data until
/// shutdown, so a pane closed earlier would otherwise leave a focus request aimed at a widget that
/// no longer exists — the pinned focus manager holds that id and swallows the next key. The value
/// is accepted one frame behind, because the grid can be drawn before the pane in the same pass.
pub(crate) fn chart_selection_widget(ctx: &egui::Context, id: u32) -> Option<egui::Id> {
    let now = ctx.cumulative_frame_nr();
    ctx.data(|data| data.get_temp::<(egui::Id, u64)>(egui::Id::unique(("chart_current_selection_id", id))))
        .filter(|(_, frame)| now.saturating_sub(*frame) <= 1)
        .map(|(widget, _)| widget)
}

/// Focuses the pane's Current Selection combo so the element a chart arrow just picked is
/// announced; does nothing when the pane is not drawing that combo.
fn chart_selection_focus(ctx: &egui::Context, id: u32) {
    if let Some(target) = chart_selection_widget(ctx, id) {
        ctx.memory_mut(|memory| memory.request_focus(target));
    }
}
/// Handles a key press in the grid. Returns whether it was a shortcut.
pub(crate) fn dispatch(app: &mut SheetApp, ctx: &egui::Context, key: Key, physical: Option<Key>, m: Modifiers, geo: &Geo, sh: &Sheet) -> bool {
    if !m.ctrl
        && !m.command
        && !m.alt
        && !m.shift
        && matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown)
        && let Some(id) = app.selected_chart()
        && let Some(chart) = sh.charts.iter().find(|c| c.id == id)
    {
        let elements = chart_selection_elements(chart);
        let current = crate::chartview::selected_element(ctx, id);
        let at = elements.iter().position(|e| *e == current).unwrap_or(0);
        let forward = matches!(key, Key::ArrowRight | Key::ArrowDown);
        let at = if forward { (at + 1) % elements.len() } else { (at + elements.len() - 1) % elements.len() };
        if let Some(element) = elements.get(at) {
            crate::chartview::select_element(ctx, id, *element);
        }
        chart_selection_focus(ctx, id);
        return true;
    }
    let mac = ctx.os() == egui::os::OperatingSystem::Mac;
    if altgr_text(ctx, m, mac) {
        return false;
    }
    let Some(shortcut) = lookup(key, physical, m, mac) else { return false };
    let (active, anchor) = app.session.active().map(|d| (d.selection.active, d.selection.anchor)).unwrap_or_default();
    match shortcut {
        Shortcut::Run(id, params) => {
            app.run_or_alert(id, params);
            app.grid.ensure_visible = true;
        }
        Shortcut::Dialog(name, params) => app.open_dialog(name, params),
        Shortcut::Date | Shortcut::Time => {
            let text = app
                .session
                .active()
                .map(|d| {
                    let now = gridcraft_engine::core::date::serial_in_system(d.wb.date_system, gridcraft_engine::calc::now_serial());
                    let (value, format) = if shortcut == Shortcut::Date { (now.floor(), "m/d/yyyy") } else { (now.fract(), "h:mm AM/PM") };
                    gridcraft_engine::display::format(&gridcraft_engine::core::Value::Number(value), format, &d.wb).text
                })
                .unwrap_or_default();
            edit_with(app, text);
        }
        Shortcut::FormulaAbove | Shortcut::ValueAbove => {
            let Some(above) = active.row.checked_sub(1).map(|r| CellRef::new(r, active.col)) else { return true };
            let text = if shortcut == Shortcut::FormulaAbove {
                app.session.active().map(|d| gridcraft_engine::display::edit_text(&d.wb, sh, above)).unwrap_or_default()
            } else {
                app.session
                    .active()
                    .and_then(|d| sh.value_ref(above).map(|v| gridcraft_engine::display::format(v, "General", &d.wb).text))
                    .unwrap_or_default()
            };
            edit_with(app, text);
        }
        Shortcut::ExtendToStart => extend(app, anchor, active, CellRef::new(0, 0)),
        Shortcut::ExtendToEnd => {
            let end = sh.used_range().map(|u| u.end).unwrap_or_default();
            extend(app, anchor, active, end);
        }
        Shortcut::ExtendToRowStart => extend(app, anchor, active, CellRef::new(active.row, 0)),
        Shortcut::ScreenRight | Shortcut::ScreenLeft => {
            let width = ((geo.cells.width() - geo.frozen_w) / geo.z).max(1.0);
            let cols = (width / sh.default_col_width.max(1.0)).floor().max(1.0) as i64;
            let dc = if shortcut == Shortcut::ScreenRight { cols } else { -cols };
            let from = app.session.active().map(|d| if m.shift { d.selection.moving_end() } else { d.selection.active });
            let _ = app.session.run("selection.move", json!({"dr": 0, "dc": dc, "extend": m.shift}));
            app.grid.ensure_visible = true;
            app.grid.reveal_moving_end = m.shift;
            app.grid.reveal_from = from;
        }
        Shortcut::Edit => app.begin_edit(None, false),
        Shortcut::PythonMode => app.toggle_python_mode(),
        Shortcut::QuickAnalysis => crate::ribbon::quick_analysis(app),
        Shortcut::ContextMenu => app.grid.context_menu = Some(geo.cell_rect(sh, active).center()),
        Shortcut::DropDown => {
            if sh.validations.iter().any(|d| d.in_cell_dropdown && d.ranges.iter().any(|r| r.contains(active))) {
                app.grid.list_picker = Some(active);
            } else if sh.has_filter_button(active) {
                let at = geo.mirror_pos(crate::grid::filter_button_rect(geo, sh, active).center());
                app.grid.filter_menu = Some((active.col, active.row, at));
            }
        }
        Shortcut::Zoom(step) => {
            let percent = (i32::from(sh.zoom).saturating_add(step)).clamp(10, 400);
            app.run_or_alert("view.zoom", json!({"percent": percent}));
        }
    }
    true
}

/// Starts editing the active cell with `text` and the caret at its end.
fn edit_with(app: &mut SheetApp, text: String) {
    app.begin_edit(Some(text), false);
    if let Some(ed) = app.editor.as_mut() {
        ed.caret = ed.text.chars().count();
    }
}

/// Selects `anchor`..`to`, keeping the anchor and the active cell.
fn extend(app: &mut SheetApp, anchor: CellRef, active: CellRef, to: CellRef) {
    let _ = app.session.run("selection.set", json!({"range": RangeRef::new(anchor, to).a1(), "active": active.a1()}));
    if let Some(d) = app.session.active_mut() {
        d.selection.anchor = anchor;
    }
    app.grid.ensure_visible = true;
    app.grid.reveal_moving_end = true;
}

#[cfg(test)]
mod chart_cycle_tests {
    use super::*;

    #[test]
    fn chart_element_cycle_only_contains_existing_elements() {
        let chart = gridcraft_engine::model::Chart {
            id: 1,
            kind: gridcraft_engine::model::ChartKind::ColumnClustered,
            anchor: Default::default(),
            title: None,
            series: vec![Default::default()],
            legend: gridcraft_engine::model::LegendPos::None,
            data_labels: false,
            data_table: None,
            gridlines: false,
            style: 2,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            format: Default::default(),
        };
        let elements = chart_selection_elements(&chart);
        assert!(elements.contains(&crate::chartview::ChartElement::Title), "the renderer's fallback series name supplies the title");
        assert!(!elements.contains(&crate::chartview::ChartElement::Legend));
        assert!(!elements.contains(&crate::chartview::ChartElement::DataLabels));
        assert!(!elements.contains(&crate::chartview::ChartElement::Gridlines));
        assert!(elements.contains(&crate::chartview::ChartElement::Series(0)));
    }
    #[test]
    fn chart_selection_shortcut_focuses_the_current_selection_combo() {
        let ctx = egui::Context::default();
        let widget = egui::Id::unique("the pane combo");
        let frame = ctx.cumulative_frame_nr();
        ctx.data_mut(|data| data.insert_temp(egui::Id::unique(("chart_current_selection_id", 7)), (widget, frame)));
        chart_selection_focus(&ctx, 7);
        assert_eq!(ctx.memory(|memory| memory.focused()), Some(widget));
    }

    /// The pane's combo id is temp data, which egui keeps until shutdown: a pane closed earlier
    /// would still answer, and the focus manager pins an id no widget owns — swallowing the key
    /// that follows. Only the frames the pane was drawing answer.
    #[test]
    fn a_selection_combo_the_pane_stopped_drawing_does_not_take_focus() {
        let ctx = egui::Context::default();
        let widget = egui::Id::unique("the closed pane combo");
        let frame = ctx.cumulative_frame_nr();
        ctx.data_mut(|data| data.insert_temp(egui::Id::unique(("chart_current_selection_id", 7)), (widget, frame)));
        for _ in 0..4 {
            ctx.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
        }
        assert!(chart_selection_widget(&ctx, 7).is_none(), "the closed pane's combo is gone");
        chart_selection_focus(&ctx, 7);
        assert_eq!(ctx.memory(|memory| memory.focused()), None, "a widget the pane no longer draws must not be focused");
    }
}

#[cfg(test)]
mod chart_element_tests {
    use super::*;
    use crate::chartview::ChartElement;
    use gridcraft_engine::model::ChartKind;

    #[test]
    fn a_radar_chart_does_not_offer_axis_titles_it_never_draws() {
        let mut chart =
            gridcraft_engine::model::Chart { kind: ChartKind::Radar, x_title: Some("Categories".into()), gridlines: true, ..Default::default() };
        let elements = chart_selection_elements(&chart);
        assert!(!elements.contains(&ChartElement::XAxisTitle), "radar dispatches before axis_titles");
        // Radar labels its categories with the `x_axis` role and its values with `y_axis`, and
        // draws its spokes: excluding the titles must not hide those elements.
        assert!(elements.contains(&ChartElement::XAxis), "radar still draws category text");
        assert!(elements.contains(&ChartElement::YAxis), "radar still draws value text");
        assert!(elements.contains(&ChartElement::Gridlines), "radar still draws its rings and spokes");

        chart.kind = ChartKind::ColumnClustered;
        let elements = chart_selection_elements(&chart);
        assert!(elements.contains(&ChartElement::XAxisTitle), "a titled column chart still draws it");
    }

    #[test]
    fn keyboard_cycling_offers_the_title_the_renderer_draws() {
        // A single unnamed series resolves to `Series1` and the renderer draws that as the title,
        // so arrow-key cycling must reach it exactly as the Current Selection combo does.
        let mut chart = gridcraft_engine::model::Chart::default();
        chart.series.push(gridcraft_engine::model::Series::default());
        assert!(chart.series[0].name.is_none());
        assert!(chart_selection_elements(&chart).contains(&ChartElement::Title), "an unnamed single series still draws a title");

        chart.series.push(gridcraft_engine::model::Series::default());
        assert!(!chart_selection_elements(&chart).contains(&ChartElement::Title), "two series without a title draw none");
    }
}
