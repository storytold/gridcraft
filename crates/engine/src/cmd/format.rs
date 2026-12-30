//! Formatting: Home › Font, Alignment, Number, Styles, Cells › Format.

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::{
    BorderLine, BorderStyle, Borders, Color, Fill, GradientFill, HAlign, NumFmt, PatternType, SharedGradient, Style, StyleId, Theme, Underline,
    VAlign, VertAlign,
};
use serde_json::{Value as Json, json};

use super::{
    CommandSpec, EngineError, Result, Session, bad, bool_param, cmd, edit, f64_param, has_doc, ok, parse_lines, split_sheet, str_param,
    target_ranges, target_sheet,
};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        // Font
        cmd!("home.bold", "Bold", ["Home", "Font"], Some("Cmd+B"), "{range?, on?: bool}", has_doc, |s, p| toggle(
            s,
            p,
            |st| st.font.bold,
            |st, v| st.font.bold = v
        )),
        cmd!("home.italic", "Italic", ["Home", "Font"], Some("Cmd+I"), "{range?, on?}", has_doc, |s, p| toggle(
            s,
            p,
            |st| st.font.italic,
            |st, v| st.font.italic = v
        )),
        cmd!(
            "home.underline",
            "Underline",
            ["Home", "Font"],
            Some("Cmd+U"),
            "{range?, on?, style?: single|double|singleAccounting|doubleAccounting}",
            has_doc,
            underline
        ),
        cmd!("home.doubleUnderline", "Double Underline", ["Home", "Font"], None, "{range?}", has_doc, |s, p| underline(
            s,
            &with(p, "style", json!("double"))
        )),
        cmd!("home.strikethrough", "Strikethrough", ["Home", "Font"], Some("Cmd+Shift+X"), "{range?, on?}", has_doc, |s, p| toggle(
            s,
            p,
            |st| st.font.strike,
            |st, v| st.font.strike = v
        )),
        cmd!("home.superscript", "Superscript", ["Home", "Font"], None, "{range?, on?}", has_doc, |s, p| toggle(
            s,
            p,
            |st| st.font.vert == VertAlign::Superscript,
            |st, v| st.font.vert = if v { VertAlign::Superscript } else { VertAlign::Baseline }
        )),
        cmd!("home.subscript", "Subscript", ["Home", "Font"], None, "{range?, on?}", has_doc, |s, p| toggle(
            s,
            p,
            |st| st.font.vert == VertAlign::Subscript,
            |st, v| st.font.vert = if v { VertAlign::Subscript } else { VertAlign::Baseline }
        )),
        cmd!("home.fontName", "Font", ["Home", "Font"], None, "{range?, name: \"Calibri\"}", has_doc, font_name),
        cmd!("home.fontSize", "Font Size", ["Home", "Font"], None, "{range?, size: 11}", has_doc, font_size),
        cmd!("home.increaseFontSize", "Increase Font Size", ["Home", "Font"], Some("Cmd+Shift+>"), "{range?}", has_doc, |s, p| step_font(s, p, true)),
        cmd!("home.decreaseFontSize", "Decrease Font Size", ["Home", "Font"], Some("Cmd+Shift+<"), "{range?}", has_doc, |s, p| step_font(
            s, p, false
        )),
        cmd!(
            "home.fontColor",
            "Font Color",
            ["Home", "Font"],
            None,
            "{range?, color: \"#C00000\" | \"auto\" | {theme: 4, tint: -0.25}}",
            has_doc,
            font_color
        ),
        cmd!("home.fillColor", "Fill Color", ["Home", "Font"], None, "{range?, color: \"#FFFF00\" | \"none\" | {theme, tint}}", has_doc, fill_color),
        cmd!(
            "home.borders",
            "Borders",
            ["Home", "Font"],
            None,
            "{range?, preset: bottom|top|left|right|none|all|outside|thickOutside|thickBottom|doubleBottom|topBottom|topThickBottom|topDoubleBottom|insideHorizontal|insideVertical|inside|diagonalDown|diagonalUp, style?: thin|medium|thick|dashed|dotted|double|hair…, color?}",
            has_doc,
            borders
        ),
        cmd!(
            "home.formatCells",
            "Format Cells…",
            ["Home", "Cells", "Format"],
            Some("Cmd+1"),
            "{range?, style: {font?, fill?: {pattern?, fg?, bg?, gradient?: {kind: {Linear|Path}, stops: [{position, color}]}}, borders?, align?: {reading_order?: Context|LeftToRight|RightToLeft|null, ...}, numFmt?, xlsxBuiltinNumFmt?, protection?}} (partial Style JSON merged in; null clears reading_order or xlsxBuiltinNumFmt, the kept XLSX locale number-format ID, which cell.get returns as xlsx_builtin_num_fmt; setting numFmt clears that ID unless paired with General and an ID 27–36 or 50–58; an ID outside 27–36 and 50–58, or one without numFmt General, is refused; a fill that names gradient replaces the old fill, and one that names pattern clears an old gradient but keeps the solid/pattern colours it does not name)",
            has_doc,
            format_cells
        ),
        // Alignment
        CommandSpec {
            shortcut_mac: Some("Cmd+L"),
            ..cmd!("home.alignLeft", "Align Left", ["Home", "Alignment"], Some("Cmd+L"), "{range?}", has_doc, |s, p| halign(s, p, HAlign::Left))
        },
        CommandSpec {
            shortcut_mac: Some("Cmd+E"),
            ..cmd!("home.alignCenter", "Center", ["Home", "Alignment"], Some("Cmd+E"), "{range?}", has_doc, |s, p| halign(s, p, HAlign::Center))
        },
        cmd!("home.alignRight", "Align Right", ["Home", "Alignment"], None, "{range?}", has_doc, |s, p| halign(s, p, HAlign::Right)),
        cmd!("home.justify", "Justify", ["Home", "Alignment"], None, "{range?}", has_doc, |s, p| halign(s, p, HAlign::Justify)),
        cmd!("home.alignTop", "Top Align", ["Home", "Alignment"], None, "{range?}", has_doc, |s, p| valign(s, p, VAlign::Top)),
        cmd!("home.alignMiddle", "Middle Align", ["Home", "Alignment"], None, "{range?}", has_doc, |s, p| valign(s, p, VAlign::Center)),
        cmd!("home.alignBottom", "Bottom Align", ["Home", "Alignment"], None, "{range?}", has_doc, |s, p| valign(s, p, VAlign::Bottom)),
        cmd!("home.wrapText", "Wrap Text", ["Home", "Alignment"], None, "{range?, on?}", has_doc, |s, p| toggle(
            s,
            p,
            |st| st.align.wrap,
            |st, v| st.align.wrap = v
        )),
        cmd!("home.shrinkToFit", "Shrink to Fit", [], None, "{range?, on?}", has_doc, |s, p| toggle(
            s,
            p,
            |st| st.align.shrink,
            |st, v| st.align.shrink = v
        )),
        cmd!("home.increaseIndent", "Increase Indent", ["Home", "Alignment"], Some("Ctrl+Alt+Tab"), "{range?}", has_doc, |s, p| indent(s, p, 1)),
        cmd!("home.decreaseIndent", "Decrease Indent", ["Home", "Alignment"], Some("Ctrl+Alt+Shift+Tab"), "{range?}", has_doc, |s, p| indent(
            s, p, -1
        )),
        cmd!(
            "home.orientation",
            "Orientation",
            ["Home", "Alignment"],
            None,
            "{range?, angle: -90..90 | \"vertical\" | \"counterclockwise\" | \"clockwise\" | \"up\" | \"down\" | 0}",
            has_doc,
            orientation
        ),
        cmd!("home.mergeCenter", "Merge & Center", ["Home", "Alignment"], None, "{range?}", has_doc, |s, p| merge(s, p, "center")),
        cmd!("home.mergeAcross", "Merge Across", ["Home", "Alignment"], None, "{range?}", has_doc, |s, p| merge(s, p, "across")),
        cmd!("home.mergeCells", "Merge Cells", ["Home", "Alignment"], None, "{range?}", has_doc, |s, p| merge(s, p, "cells")),
        cmd!("home.unmergeCells", "Unmerge Cells", ["Home", "Alignment"], None, "{range?}", has_doc, |s, p| merge(s, p, "unmerge")),
        // Number
        cmd!(
            "home.numberFormat",
            "Number Format",
            ["Home", "Number"],
            None,
            "{range?, format: \"General\"|\"Number\"|\"Currency\"|\"Accounting\"|\"Short Date\"|\"Long Date\"|\"Time\"|\"Percentage\"|\"Fraction\"|\"Scientific\"|\"Text\" | code: \"0.00\"}",
            has_doc,
            number_format
        ),
        cmd!(
            "home.accounting",
            "Accounting Number Format",
            ["Home", "Number"],
            None,
            "{range?, symbol?: string (defaults to preferred currency)}",
            has_doc,
            accounting
        ),
        cmd!("home.percent", "Percent Style", ["Home", "Number"], Some("Ctrl+Shift+%"), "{range?}", has_doc, |s, p| set_fmt(s, p, "0%")),
        cmd!("home.comma", "Comma Style", ["Home", "Number"], None, "{range?}", has_doc, |s, p| set_fmt(s, p, COMMA)),
        cmd!("home.increaseDecimal", "Increase Decimal", ["Home", "Number"], None, "{range?}", has_doc, |s, p| decimals(s, p, 1)),
        cmd!("home.decreaseDecimal", "Decrease Decimal", ["Home", "Number"], None, "{range?}", has_doc, |s, p| decimals(s, p, -1)),
        // Styles
        cmd!(
            "home.cellStyle",
            "Cell Styles",
            ["Home", "Styles"],
            None,
            "{range?, name: \"Good\"|\"Bad\"|\"Neutral\"|\"Heading 1\"|\"Title\"|\"Total\"|\"Accent1\"…|\"Normal\"}",
            has_doc,
            cell_style
        ),
        // Cells › Format
        cmd!(
            "home.rowHeight",
            "Row Height…",
            ["Home", "Cells", "Format"],
            None,
            "{sheet?, rows?: \"2:5\" | \"2:2,4:5\" | \"Sheet2!2:5\", height: 20 (pixels) | points: 15}",
            has_doc,
            row_height
        ),
        cmd!(
            "home.columnWidth",
            "Column Width…",
            ["Home", "Cells", "Format"],
            None,
            "{sheet?, cols?: \"B:D\" | \"B:B,D:F\" | \"Sheet2!B:D\", width: 64 (pixels) | chars: 8.43}",
            has_doc,
            col_width
        ),
        cmd!("home.autofitRowHeight", "AutoFit Row Height", ["Home", "Cells", "Format"], None, "{sheet?, rows?}", has_doc, autofit_rows),
        cmd!("home.autofitColumnWidth", "AutoFit Column Width", ["Home", "Cells", "Format"], None, "{sheet?, cols?}", has_doc, autofit_cols),
        cmd!("home.defaultWidth", "Default Width…", ["Home", "Cells", "Format"], None, "{sheet?, width: 64 (pixels)}", has_doc, default_width),
        cmd!("home.hideRows", "Hide Rows", ["Home", "Cells", "Format", "Hide & Unhide"], Some("Cmd+9"), "{sheet?, rows?}", has_doc, |s, p| hide(
            s, p, true, true
        )),
        cmd!("home.hideColumns", "Hide Columns", ["Home", "Cells", "Format", "Hide & Unhide"], Some("Cmd+0"), "{sheet?, cols?}", has_doc, |s, p| {
            hide(s, p, false, true)
        }),
        cmd!(
            "home.unhideRows",
            "Unhide Rows",
            ["Home", "Cells", "Format", "Hide & Unhide"],
            Some("Cmd+Shift+9"),
            "{sheet?, rows?}",
            has_doc,
            |s, p| hide(s, p, true, false)
        ),
        cmd!(
            "home.unhideColumns",
            "Unhide Columns",
            ["Home", "Cells", "Format", "Hide & Unhide"],
            Some("Cmd+Shift+0"),
            "{sheet?, cols?}",
            has_doc,
            |s, p| hide(s, p, false, false)
        ),
        cmd!("home.lockCell", "Lock Cell", ["Home", "Cells", "Format"], None, "{range?, on?}", has_doc, |s, p| toggle(
            s,
            p,
            |st| st.protection.locked,
            |st, v| st.protection.locked = v
        )),
    ]
}

const ACCOUNTING: &str = "_(\"$\"* #,##0.00_);_(\"$\"* \\(#,##0.00\\);_(\"$\"* \"-\"??_);_(@_)";
const COMMA: &str = "_(* #,##0.00_);_(* \\(#,##0.00\\);_(* \"-\"??_);_(@_)";

/// Accounting Number Format with the currency symbol to use (Excel's own button takes the system
/// currency; `symbol` is how the control channel picks another one, e.g. `"L"` for lempiras).
/// Without `symbol` the saved default currency and position apply (Options › General); an
/// explicit `symbol` always goes before the number.
fn accounting(s: &mut Session, p: &Json) -> Result<Json> {
    let code = match str_param(p, "symbol") {
        Some(symbol) => {
            // Explicit symbols keep their historical prefix behavior.
            if symbol.contains(['"', '\\']) || symbol.chars().any(char::is_control) {
                return Err(bad("home.accounting", "the symbol can't contain a quote, a backslash or a control character"));
            }
            accounting_format(symbol)
        }
        None => preferred_accounting_format(&s.prefs),
    };
    set_fmt(s, p, &code)
}

fn accounting_format(symbol: &str) -> String {
    let symbol = format!("\"{symbol}\"");
    format!("_({symbol}* #,##0.00_);_({symbol}* \\(#,##0.00\\);_({symbol}* \"-\"??_);_(@_)")
}

/// Accounting format with the currency written after the amount.
fn accounting_format_suffix(symbol: &str) -> String {
    format!(r#"_-* #,##0.00\ "{symbol}"_-;\-* #,##0.00\ "{symbol}"_-;_-* "-"??\ "{symbol}"_-;_-@_-"#)
}

/// The format used by the Accounting button and Number Format dropdown.
pub fn preferred_accounting_format(prefs: &crate::Prefs) -> String {
    let (symbol, auto_suffix) = match prefs.default_accounting_currency.as_str() {
        "EUR" => ("€", true),
        "GBP" => ("£", false),
        "CHF" => ("CHF", false),
        _ => ("$", false),
    };
    let suffix = match prefs.accounting_symbol_position.as_str() {
        "before" => false,
        "after" => true,
        _ => auto_suffix,
    };
    if suffix { accounting_format_suffix(symbol) } else { accounting_format(symbol) }
}

fn with(p: &Json, key: &str, v: Json) -> Json {
    let mut m = p.as_object().cloned().unwrap_or_default();
    m.insert(key.into(), v);
    Json::Object(m)
}

/// Applies `f` to the style of every targeted cell (whole rows/columns set the line format too).
pub(crate) fn apply_style(s: &mut Session, p: &Json, f: impl Fn(&mut Style)) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let ranges = target_ranges(s, p)?;
    let guarded = s.doc()?.wb.sheet(sheet).is_some_and(|sh| sh.protection.is_some());
    if s.doc()?.wb.sheet(sheet).is_some_and(|sh| sh.protection.as_ref().is_some_and(|pr| !pr.format_cells)) {
        return Err(EngineError::Other("The cell or chart you're trying to change is on a protected sheet.".into()));
    }
    edit(s, |cx| {
        // Formatting on a protected sheet keeps the cell's permission flags: a format call
        // that flips `locked` from the format permission would authorize content edits that
        // the password should still gate, so those flags may not change (Excel keeps that
        // checkbox disabled while the sheet is protected).
        const FLAG_GUARD: &str = "You can't change cell protection on a protected sheet. Unprotect it first.";
        macro_rules! guard_flags {
            ($old:expr, $new:expr) => {
                if guarded && cx.wb.styles.get($old).protection != cx.wb.styles.get($new).protection {
                    return Err(EngineError::Other(FLAG_GUARD.into()));
                }
            };
        }
        let mut cache: std::collections::HashMap<StyleId, StyleId> = std::collections::HashMap::new();
        for r in &ranges {
            let full_rows = r.is_full_rows();
            let full_cols = r.is_full_cols();
            if full_rows || full_cols {
                // Line formats.
                let lines: Vec<u32> = if full_rows && !full_cols { (r.start.row..=r.end.row).collect() } else { (r.start.col..=r.end.col).collect() };
                for line in lines {
                    let cur = {
                        let sh = cx.wb.sheet(sheet);
                        let info = if full_rows && !full_cols { sh.and_then(|s| s.rows.get(&line)) } else { sh.and_then(|s| s.cols.get(&line)) };
                        info.and_then(|i| i.style).unwrap_or_default()
                    };
                    let new = *cache.entry(cur).or_insert_with(|| cx.wb.styles.derive(cur, &f));
                    guard_flags!(cur, new);
                    let sh = cx.sheet_mut(sheet)?;
                    let map = if full_rows && !full_cols { &mut sh.rows } else { &mut sh.cols };
                    map.entry(line).or_default().style = Some(new);
                }
                // Existing cells in those lines.
                let cells: Vec<(CellRef, StyleId)> =
                    cx.wb.sheet(sheet).map(|sh| sh.cells.iter_range(*r).map(|(c, x)| (c, x.style)).collect()).unwrap_or_default();
                for (c, st) in &cells {
                    let new = *cache.entry(*st).or_insert_with(|| cx.wb.styles.derive(*st, &f));
                    guard_flags!(*st, new);
                    cx.sheet_mut(sheet)?.set_style(*c, new);
                }
                // Formatting touched these cells: re-fit their rows (Excel auto-fits).
                cx.fit_rows.extend(cells.iter().map(|(c, _)| (sheet, c.row)));
                continue;
            }
            if r.count() > 4_000_000 {
                return Err(bad("format", "selection too large to format cell by cell"));
            }
            if r.height() <= 100_000 {
                cx.fit_rows.extend((r.start.row..=r.end.row).map(|row| (sheet, row)));
            }
            for c in r.iter() {
                let st = cx.wb.sheet(sheet).map(|sh| sh.style_id(c)).unwrap_or_default();
                let new = *cache.entry(st).or_insert_with(|| cx.wb.styles.derive(st, &f));
                if new != st {
                    guard_flags!(st, new);
                    cx.sheet_mut(sheet)?.set_style(c, new);
                }
            }
        }
        Ok(Json::Null)
    })
}

/// The style of the active cell (what toggles read).
pub(crate) fn active_style(s: &Session) -> Result<Style> {
    let d = s.doc()?;
    let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
    Ok(d.wb.styles.get(sh.style_id(d.selection.active)).clone())
}

fn toggle(s: &mut Session, p: &Json, get: fn(&Style) -> bool, set: fn(&mut Style, bool)) -> Result<Json> {
    let on = match bool_param(p, "on") {
        Some(v) => v,
        None => !get(&active_style(s)?),
    };
    apply_style(s, p, |st| set(st, on))?;
    Ok(json!({"on": on}))
}

fn underline(s: &mut Session, p: &Json) -> Result<Json> {
    let style = match str_param(p, "style").unwrap_or("single") {
        "double" => Underline::Double,
        "singleAccounting" => Underline::SingleAccounting,
        "doubleAccounting" => Underline::DoubleAccounting,
        "none" => Underline::None,
        _ => Underline::Single,
    };
    let cur = active_style(s)?.font.underline;
    let on = bool_param(p, "on").unwrap_or(cur != style);
    let u = if on { style } else { Underline::None };
    apply_style(s, p, |st| st.font.underline = u)?;
    Ok(json!({"on": on}))
}

fn font_name(s: &mut Session, p: &Json) -> Result<Json> {
    let Some(name) = str_param(p, "name").map(str::to_string) else { return Err(bad("home.fontName", "missing `name`")) };
    apply_style(s, p, |st| {
        st.font.name = name.clone();
        st.font.charset = None;
        st.font.family = None;
    })
}

fn font_size(s: &mut Session, p: &Json) -> Result<Json> {
    let size = f64_param(p, "size").ok_or_else(|| bad("home.fontSize", "missing `size`"))?;
    if !(1.0..=409.0).contains(&size) {
        return Err(EngineError::Other("The number must be between 1 and 409.".into()));
    }
    let size = ((size * 2.0).round() / 2.0) as f32;
    apply_style(s, p, |st| st.font.size = size)
}

const SIZES: [f32; 16] = [8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 24.0, 28.0, 36.0, 48.0, 72.0, 96.0, 409.0];

fn step_font(s: &mut Session, p: &Json, up: bool) -> Result<Json> {
    let cur = active_style(s)?.font.size;
    let next =
        if up { SIZES.iter().copied().find(|x| *x > cur).unwrap_or(409.0) } else { SIZES.iter().rev().copied().find(|x| *x < cur).unwrap_or(1.0) };
    apply_style(s, p, |st| st.font.size = next)?;
    Ok(json!({"size": next}))
}

pub(crate) fn color_param(v: Option<&Json>) -> Option<Color> {
    match v? {
        Json::String(s) if s.eq_ignore_ascii_case("auto") || s.eq_ignore_ascii_case("automatic") || s.eq_ignore_ascii_case("none") => {
            Some(Color::Auto)
        }
        Json::String(s) => Color::from_hex(s),
        Json::Object(o) => {
            let theme = o.get("theme")?.as_u64()? as u8;
            let tint = o.get("tint").and_then(Json::as_f64).unwrap_or(0.0);
            Some(Color::Theme(theme.min(11), (tint.clamp(-1.0, 1.0) * 1000.0) as i16))
        }
        _ => None,
    }
}

fn font_color(s: &mut Session, p: &Json) -> Result<Json> {
    let c = color_param(p.get("color")).ok_or_else(|| bad("home.fontColor", "missing or invalid `color`"))?;
    apply_style(s, p, |st| st.font.color = c)
}

fn fill_color(s: &mut Session, p: &Json) -> Result<Json> {
    let c = color_param(p.get("color")).ok_or_else(|| bad("home.fillColor", "missing or invalid `color`"))?;
    apply_style(s, p, |st| st.fill = if c == Color::Auto { Fill::default() } else { Fill::solid(c) })
}

fn border_style(name: &str) -> BorderStyle {
    match name {
        "medium" => BorderStyle::Medium,
        "thick" => BorderStyle::Thick,
        "dashed" => BorderStyle::Dashed,
        "dotted" => BorderStyle::Dotted,
        "double" => BorderStyle::Double,
        "hair" => BorderStyle::Hair,
        "mediumDashed" => BorderStyle::MediumDashed,
        "dashDot" => BorderStyle::DashDot,
        "mediumDashDot" => BorderStyle::MediumDashDot,
        "dashDotDot" => BorderStyle::DashDotDot,
        "slantDashDot" => BorderStyle::SlantDashDot,
        "none" => BorderStyle::None,
        _ => BorderStyle::Thin,
    }
}

/// The presets `home.borders` applies; any other name is rejected. The catalog text of the
/// command lists the same names.
pub(crate) const BORDER_PRESETS: [&str; 18] = [
    "bottom",
    "top",
    "left",
    "right",
    "none",
    "all",
    "outside",
    "thickOutside",
    "thickBottom",
    "doubleBottom",
    "topBottom",
    "topThickBottom",
    "topDoubleBottom",
    "insideHorizontal",
    "insideVertical",
    "inside",
    "diagonalDown",
    "diagonalUp",
];

/// Applies a preset cell border layout across the target ranges, rejecting invalid or unknown presets.
fn borders(s: &mut Session, p: &Json) -> Result<Json> {
    // A missing or null preset means the default, like the other optional parameters.
    let preset = match p.get("preset").filter(|v| !v.is_null()) {
        None => "bottom".to_string(),
        Some(v) => v.as_str().ok_or_else(|| bad("home.borders", "expected a string border preset"))?.to_string(),
    };
    if !BORDER_PRESETS.contains(&preset.as_str()) {
        return Err(bad("home.borders", format!("unknown border preset `{preset}`")));
    }
    let color = color_param(p.get("color")).unwrap_or(Color::Auto);
    let base = border_style(str_param(p, "style").unwrap_or("thin"));
    let sheet = target_sheet(s, p)?;
    let ranges = target_ranges(s, p)?;
    if s.doc()?.wb.sheet(sheet).is_some_and(|sh| sh.protection.as_ref().is_some_and(|pr| !pr.format_cells)) {
        return Err(EngineError::Other("The cell or chart you're trying to change is on a protected sheet.".into()));
    }
    edit(s, |cx| {
        for r in &ranges {
            if r.count() > 2_000_000 {
                return Err(bad("home.borders", "selection too large"));
            }
            for c in r.iter() {
                let (top, bottom, left, right) = (c.row == r.start.row, c.row == r.end.row, c.col == r.start.col, c.col == r.end.col);
                let st = cx.wb.sheet(sheet).map(|sh| sh.style_id(c)).unwrap_or_default();
                let line = |style: BorderStyle| BorderLine { style, color };
                let new = cx.wb.styles.derive(st, |s| {
                    let b = &mut s.borders;
                    match preset.as_str() {
                        "none" => *b = Borders::default(),
                        "all" => {
                            b.top = line(base);
                            b.bottom = line(base);
                            b.left = line(base);
                            b.right = line(base);
                        }
                        "outside" | "thickOutside" => {
                            let st = if preset == "thickOutside" { BorderStyle::Thick } else { base };
                            if top {
                                b.top = line(st);
                            }
                            if bottom {
                                b.bottom = line(st);
                            }
                            if left {
                                b.left = line(st);
                            }
                            if right {
                                b.right = line(st);
                            }
                        }
                        "inside" | "insideHorizontal" | "insideVertical" => {
                            if preset != "insideVertical" {
                                if !top {
                                    b.top = line(base);
                                }
                                if !bottom {
                                    b.bottom = line(base);
                                }
                            }
                            if preset != "insideHorizontal" {
                                if !left {
                                    b.left = line(base);
                                }
                                if !right {
                                    b.right = line(base);
                                }
                            }
                        }
                        "top" if top => b.top = line(base),
                        "bottom" if bottom => b.bottom = line(base),
                        "left" if left => b.left = line(base),
                        "right" if right => b.right = line(base),
                        "thickBottom" if bottom => b.bottom = line(BorderStyle::Thick),
                        "doubleBottom" if bottom => b.bottom = line(BorderStyle::Double),
                        "topBottom" => {
                            if top {
                                b.top = line(base);
                            }
                            if bottom {
                                b.bottom = line(base);
                            }
                        }
                        "topThickBottom" => {
                            if top {
                                b.top = line(base);
                            }
                            if bottom {
                                b.bottom = line(BorderStyle::Thick);
                            }
                        }
                        "topDoubleBottom" => {
                            if top {
                                b.top = line(base);
                            }
                            if bottom {
                                b.bottom = line(BorderStyle::Double);
                            }
                        }
                        "diagonalDown" => b.diag_down = line(base),
                        "diagonalUp" => b.diag_up = line(base),
                        _ => {}
                    }
                });
                cx.sheet_mut(sheet)?.set_style(c, new);
                if preset == "none" {
                    // A shared line can be stored on either cell. Selected cells are handled
                    // by this loop; remove only facing edges outside this range.
                    for (boundary, dr, dc) in [(top, -1, 0), (bottom, 1, 0), (left, 0, -1), (right, 0, 1)] {
                        if !boundary {
                            continue;
                        }
                        let Some(neighbor) = c.offset(dr, dc) else { continue };
                        let st = cx.wb.sheet(sheet).map(|sh| sh.style_id(neighbor)).unwrap_or_default();
                        let new = cx.wb.styles.derive(st, |s| {
                            let edge = match (dr, dc) {
                                (-1, _) => &mut s.borders.bottom,
                                (1, _) => &mut s.borders.top,
                                (_, -1) => &mut s.borders.right,
                                _ => &mut s.borders.left,
                            };
                            *edge = BorderLine::default();
                        });
                        if new != st {
                            cx.sheet_mut(sheet)?.set_style(neighbor, new);
                        }
                    }
                }
            }
        }
        Ok(Json::Null)
    })
}

/// Serialize a complete style for Format Cells, where an omitted key leaves the target unchanged.
pub fn format_cells_style_json(style: &Style) -> serde_json::Result<Json> {
    let mut value = serde_json::to_value(style)?;
    if let Some(font) = value.get_mut("font").and_then(Json::as_object_mut) {
        for (key, enabled) in [("shadow", style.font.shadow), ("condense", style.font.condense), ("extend", style.font.extend)] {
            font.insert(key.into(), Json::Bool(enabled));
        }
    }
    Ok(value)
}

fn format_cells(s: &mut Session, p: &Json) -> Result<Json> {
    let Some(mut patch) = p.get("style").map(snake_case_keys) else {
        // Menu invocation without params: the UI opens the dialog.
        s.ui_requests.push(crate::UiRequest::Dialog("formatCells".into(), json!({})));
        return ok();
    };
    if let Some(fields) = patch.as_object_mut() {
        if let Some(id) = fields.get("xlsx_builtin_num_fmt").filter(|id| !id.is_null()) {
            if !id
                .as_u64()
                .and_then(|id| u32::try_from(id).ok())
                .is_some_and(|id| NumFmt::default().with_xlsx_builtin_id(id).xlsx_builtin_id().is_some())
            {
                return Err(bad("home.formatCells", "xlsxBuiltinNumFmt must be a locale-dependent XLSX ID (27–36 or 50–58) or null"));
            }
            match fields.get("num_fmt").and_then(Json::as_str) {
                Some("General") => {}
                // A whole style returned by cell.get carries the old ID even when the
                // caller changes its code. Keep that round trip independent of selection.
                Some(_) if serde_json::from_value::<Style>(Json::Object(fields.clone())).is_ok() => {
                    fields.insert("xlsx_builtin_num_fmt".into(), Json::Null);
                }
                _ => return Err(bad("home.formatCells", "A partial style can set xlsxBuiltinNumFmt only together with numFmt set to General")),
            }
        } else if fields.contains_key("num_fmt") {
            // A code-only edit replaces the retained ID, including when choosing General.
            fields.entry("xlsx_builtin_num_fmt").or_insert(Json::Null);
        }
    }
    // Validate by merging into the active style once.
    let base = serde_json::to_value(active_style(s)?).map_err(|e| EngineError::Other(e.to_string()))?;
    let merged = merge_style_json(base, &patch);
    let _: Style = parse_style(merged)?;
    // A replacement gradient is parsed and normalised once; each derived style gets the same
    // shared handle, so N distinct source styles do not retain N copies of its stops. The patch
    // used per cell drops the gradient JSON, which the handle supplies instead.
    let shared_gradient = patch
        .get("fill")
        .and_then(|f| f.get("gradient"))
        .and_then(|g| serde_json::from_value::<GradientFill>(g.clone()).ok())
        .map(|g| SharedGradient::new(GradientFill::new(g.kind, g.stops)));
    let mut cell_patch = patch.clone();
    if shared_gradient.is_some()
        && let Some(fill) = cell_patch.get_mut("fill").and_then(Json::as_object_mut)
    {
        fill.remove("gradient");
    }
    let keeps_existing_fill_type = patch.get("fill").is_none_or(|f| f.get("pattern").is_none() && f.get("gradient").is_none());
    // The warning is for an edit that turns an effect on, not one that leaves it as it was.
    let turned_on = std::cell::Cell::new(false);
    apply_style(s, p, |st| {
        // Leave an existing gradient out of the per-style JSON round trip: an imported fill can
        // share a stop list of thousands of stops across many styles, and serializing, parsing
        // and normalizing it once per destination would dominate an unrelated formatting edit.
        // The shared handle is put back below; a replacement gradient is parsed once above.
        let old_gradient = st.fill.gradient.take();
        let parsed = serde_json::to_value(&*st).ok().and_then(|cur| parse_style(merge_style_json(cur, &cell_patch)).ok());
        st.fill.gradient = old_gradient;
        if let Some(mut new) = parsed {
            if let Some(shared) = &shared_gradient {
                new.fill.gradient = Some(shared.clone());
                new.fill.pattern = PatternType::None;
                new.fill.fg = Color::Auto;
                new.fill.bg = Color::Auto;
            } else if keeps_existing_fill_type && let Some(gradient) = &st.fill.gradient {
                // The patch leaves the fill alone (or changes only fg/bg), so the cell keeps the
                // gradient it had: restore the original shared handle and the normalized fill
                // fields a gradient keeps (pattern/fg/bg are ignored on a gradient fill).
                new.fill.gradient = Some(gradient.clone());
                new.fill.pattern = PatternType::None;
                new.fill.fg = Color::Auto;
                new.fill.bg = Color::Auto;
            }
            let (old, now) = (&st.font, &new.font);
            if (now.outline && !old.outline) || (now.shadow && !old.shadow) || (now.condense && !old.condense) || (now.extend && !old.extend) {
                turned_on.set(true);
            }
            *st = new;
        }
    })?;
    // A number format set here widens columns as the ribbon's do (observed: Excel 16.0).
    if patch.get("num_fmt").is_some() {
        widen_for_numbers(s, p)?;
    }
    if turned_on.get() {
        return Ok(json!({"warnings": [UNDRAWN_FONT_EFFECTS]}));
    }
    ok()
}

const UNDRAWN_FONT_EFFECTS: &str = "Outline, shadow, condense and extend font effects are kept and saved, but GridCraft doesn't draw them yet.";

/// The style patch with camelCase keys (`numFmt`, `diagDown`, as documented) renamed to the
/// style's own snake_case (`num_fmt`, `diag_down`). Keys starting with a capital (`Rgb`) stay.
fn snake_case_keys(v: &Json) -> Json {
    match v {
        Json::Object(m) => Json::Object(
            m.iter()
                .map(|(k, v)| {
                    let key = if k.starts_with(|c: char| c.is_ascii_lowercase()) {
                        k.chars().fold(String::new(), |mut out, c| {
                            if c.is_ascii_uppercase() {
                                out.push('_');
                            }
                            out.push(c.to_ascii_lowercase());
                            out
                        })
                    } else {
                        k.clone()
                    };
                    (key, snake_case_keys(v))
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

fn parse_style(v: Json) -> Result<Style> {
    let mut st: Style = serde_json::from_value(v).map_err(|e| bad("home.formatCells", e.to_string()))?;
    st.fill.normalize();
    Ok(st)
}

/// Deep-merges `patch` into `base` (objects merge, everything else replaces). The fill is
/// replaced as a whole: a solid fill must be able to clear an older gradient.
pub(crate) fn merge_style_json(mut base: Json, patch: &Json) -> Json {
    if let (Json::Object(b), Json::Object(p)) = (&mut base, patch)
        && let Some(fill) = p.get("fill")
    {
        // A partial fill patch that names no fill type starts from the fill the cell already has:
        // patching `fg` alone keeps a solid, pattern or gradient fill's type and background.
        // A `gradient` patch, or a `pattern` patch over a gradient, starts from the default fill:
        // the old gradient and its automatic colours must not linger, and a named colour must
        // replace the old variant object rather than deep-merge beside it (e.g. a `Theme`
        // foreground beside an old `Rgb` one, which is no valid `Color`). A `pattern` patch over
        // a non-gradient fill keeps the colours it does not name, so a pattern-only patch behaves
        // as it did before gradients existed. An omitted `bg` then defaults to the automatic
        // value Excel itself writes (a solid fill is patternType="solid" with fgColor and
        // bgColor indexed="64"), holding the documented "all keys optional" contract.
        let types = fill.as_object().is_some_and(|f| f.contains_key("pattern") || f.contains_key("gradient"));
        let pattern_patch = fill.as_object().is_some_and(|f| f.contains_key("pattern") && !f.contains_key("gradient"));
        let start = match b.get("fill") {
            Some(cur) if !types => {
                // A colour-only patch names no fill type, so keep the type, the other colour and
                // any gradient. A colour it does name must replace the whole `Color` object:
                // deep-merging `{"Theme": …}` beside an old `{"Rgb": …}` is no valid `Color`.
                let mut kept = cur.clone();
                if let Some(obj) = kept.as_object_mut() {
                    for key in ["fg", "bg"] {
                        if fill.get(key).is_some() {
                            obj.remove(key);
                        }
                    }
                }
                kept
            }
            Some(cur) if pattern_patch && !cur.get("gradient").is_some_and(|g| !g.is_null()) => {
                let mut kept = cur.clone();
                if let Some(obj) = kept.as_object_mut() {
                    obj.remove("gradient");
                    for key in ["pattern", "fg", "bg"] {
                        if fill.get(key).is_some() {
                            obj.remove(key);
                        }
                    }
                }
                kept
            }
            _ => serde_json::to_value(Fill::default()).unwrap_or(Json::Null),
        };
        let fill = match fill {
            Json::Object(_) => merge_json(start, fill),
            other => other.clone(),
        };
        b.insert("fill".into(), fill);
    }
    merge_json(base, patch)
}

/// Deep-merges `patch` into `base` (objects merge, everything else replaces).
pub(crate) fn merge_json(mut base: Json, patch: &Json) -> Json {
    match (&mut base, patch) {
        (Json::Object(b), Json::Object(p)) => {
            for (k, v) in p {
                let cur = b.remove(k).unwrap_or(Json::Null);
                b.insert(k.clone(), merge_json(cur, v));
            }
            base
        }
        (_, p) => p.clone(),
    }
}

fn halign(s: &mut Session, p: &Json, a: HAlign) -> Result<Json> {
    // Clicking the active alignment again returns to General.
    let cur = active_style(s)?.align.h;
    let a = if cur == a && p.get("on").is_none() { HAlign::General } else { a };
    apply_style(s, p, |st| st.align.h = a)
}

fn valign(s: &mut Session, p: &Json, a: VAlign) -> Result<Json> {
    apply_style(s, p, |st| st.align.v = a)
}

fn indent(s: &mut Session, p: &Json, d: i32) -> Result<Json> {
    apply_style(s, p, |st| {
        st.align.indent = (st.align.indent as i32 + d).clamp(0, 250) as u8;
        if st.align.indent > 0 && matches!(st.align.h, HAlign::General | HAlign::Center | HAlign::Fill | HAlign::Justify | HAlign::CenterAcross) {
            st.align.h = HAlign::Left;
        }
    })
}

fn orientation(s: &mut Session, p: &Json) -> Result<Json> {
    let angle: i16 = match p.get("angle") {
        Some(Json::Number(n)) => n.as_f64().unwrap_or(0.0).clamp(-90.0, 90.0) as i16,
        Some(Json::String(t)) => match t.as_str() {
            "vertical" => 255,
            "counterclockwise" => 45,
            "clockwise" => -45,
            "up" => 90,
            "down" => -90,
            _ => 0,
        },
        _ => 0,
    };
    apply_style(s, p, |st| st.align.rotation = angle)
}

fn merge(s: &mut Session, p: &Json, how: &str) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let ranges = target_ranges(s, p)?;
    let how =
        if how == "center" && s.doc()?.wb.sheet(sheet).is_some_and(|sh| ranges.iter().all(|r| sh.merges.contains(r))) { "unmerge" } else { how };
    // Excel has no merged cells in a table (a file with one loses the table when Excel opens it):
    // merging there is refused, unmerging is still allowed.
    if how != "unmerge" && s.doc()?.wb.sheet(sheet).is_some_and(|sh| sh.tables.iter().any(|t| ranges.iter().any(|r| t.range.intersects(r)))) {
        return Err(EngineError::Other("You can't merge cells in a table.".into()));
    }
    edit(s, |cx| {
        let mut touched = Vec::new();
        // Areas whose merging changes: a merged cell blocks a dynamic array's spill.
        let mut areas: Vec<RangeRef> = ranges.clone();
        for r in &ranges {
            let sh = cx.sheet_mut(sheet)?;
            areas.extend(sh.merges.iter().filter(|m| m.intersects(r)));
            sh.merges.retain(|m| !m.intersects(r));
            match how {
                "unmerge" => {}
                "across" => {
                    for row in r.start.row..=r.end.row {
                        let m = RangeRef::new(CellRef::new(row, r.start.col), CellRef::new(row, r.end.col));
                        if !m.is_single() {
                            sh.merges.push(m);
                            // As below: only the first value of each row survives.
                            let others: Vec<CellRef> = sh.cells.iter_range(m).map(|(c, _)| c).filter(|c| *c != m.start).collect();
                            for c in others {
                                if let Some(mut cell) = sh.cells.get(c).cloned() {
                                    cell.clear_content();
                                    sh.set_cell(c, cell);
                                }
                                touched.push((sheet, c));
                            }
                        }
                    }
                }
                _ => {
                    if !r.is_single() {
                        sh.merges.push(*r);
                    }
                    // Only the upper-left value survives (Excel warns about this).
                    if r.count() <= 1_000_000 {
                        let others: Vec<CellRef> = sh.cells.iter_range(*r).map(|(c, _)| c).filter(|c| *c != r.start).collect();
                        for c in others {
                            if let Some(mut cell) = sh.cells.get(c).cloned() {
                                cell.clear_content();
                                sh.set_cell(c, cell);
                            }
                            touched.push((sheet, c));
                        }
                    }
                }
            }
        }
        // Spills over the areas, and blocked ones that could reach them, are evaluated again.
        let sh = cx.sheet_mut(sheet)?;
        for a in &areas {
            touched.extend(sh.spill_ranges.iter().filter(|(_, r)| r.intersects(a)).map(|(anchor, _)| (sheet, *anchor)));
            let reach = RangeRef::new(CellRef::new(0, 0), a.end);
            let blocked = sh
                .cells
                .iter_range(reach)
                // A Python cell's result is blocked and unblocked like a formula's.
                .filter(|(_, x)| {
                    (x.formula.is_some() || x.py.is_some()) && x.value == gridcraft_core::Value::Error(gridcraft_core::CellError::Spill)
                });
            touched.extend(blocked.map(|(c, _)| (sheet, c)));
        }
        cx.changed.extend(touched);
        Ok(())
    })?;
    if how == "center" {
        apply_style(s, p, |st| st.align.h = HAlign::Center)?;
    }
    ok()
}

/// Ribbon format names → codes.
pub fn format_code_for(name: &str) -> &str {
    match name {
        "General" => "General",
        "Number" => "0.00",
        "Currency" => "\"$\"#,##0.00",
        "Accounting" => ACCOUNTING,
        "Short Date" => "m/d/yyyy",
        "Long Date" => "[$-F800]dddd, mmmm dd, yyyy",
        "Time" => "[$-F400]h:mm:ss AM/PM",
        "Percentage" => "0.00%",
        "Fraction" => "# ?/?",
        "Scientific" => "0.00E+00",
        "Text" => "@",
        "Comma" => COMMA,
        other => other,
    }
}

/// Applies a named number format or an explicit format code.
/// The Accounting preset follows the saved currency preferences unless an explicit code is supplied.
fn number_format(s: &mut Session, p: &Json) -> Result<Json> {
    let code = str_param(p, "code")
        .map(str::to_string)
        .or_else(|| {
            str_param(p, "format")
                .map(|format| if format == "Accounting" { preferred_accounting_format(&s.prefs) } else { format_code_for(format).to_string() })
        })
        .ok_or_else(|| bad("home.numberFormat", "missing `format` or `code`"))?;
    set_fmt(s, p, &code)
}

/// How many stored cells [`widen_for_numbers`] looks at in one command.
const MAX_WIDEN_CELLS: usize = 1_000_000;

fn set_fmt(s: &mut Session, p: &Json, code: &str) -> Result<Json> {
    let nf = NumFmt::new(code);
    apply_style(s, p, |st| st.num_fmt = nf.clone())?;
    widen_for_numbers(s, p)
}

/// After a number format from the ribbon (Increase Decimal, Comma Style, the Number Format list…) or
/// Format Cells, a column nobody sized by hand widens so the formatted numbers in the target fit,
/// instead of showing ####. Observed in Excel 16.0 (build 17932): a column at the default width, AutoFitted, or
/// widened this way before widens to the widest number in the range, also with Wrap Text and a large
/// font. A width set with Column Width (or by dragging) stays, even when it equals the default. Hidden
/// columns, text, General numbers (they round to fit), shrink-to-fit and merged cells don't widen,
/// and columns never narrow.
fn widen_for_numbers(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let ranges = target_ranges(s, p)?;
    let measure = s.text_width.clone();
    edit(s, |cx| {
        let Some(sh) = cx.wb.sheet(sheet) else { return Ok(Json::Null) };
        let Some(used) = sh.used_range() else { return Ok(Json::Null) };
        if sh.show_formulas {
            return Ok(Json::Null);
        }
        let targets: Vec<RangeRef> = ranges.iter().filter_map(|r| r.intersection(&used)).collect();
        // Merged areas over the targets as sorted row intervals per column, so each cell is checked
        // with a binary search rather than a scan of every merge.
        let mut merged: std::collections::HashMap<u32, Vec<(u32, u32)>> = Default::default();
        for m in sh.merges.iter().filter(|m| !m.is_single()) {
            for x in targets.iter().filter_map(|r| m.intersection(r)) {
                for col in x.start.col..=x.end.col {
                    merged.entry(col).or_default().push((m.start.row, m.end.row));
                }
            }
        }
        for v in merged.values_mut() {
            v.sort_unstable();
            v.dedup();
        }
        let in_merge = |c: CellRef| {
            merged.get(&c.col).is_some_and(|v| {
                let i = v.partition_point(|&(r0, _)| r0 <= c.row);
                i > 0 && v.get(i - 1).is_some_and(|&(_, r1)| c.row <= r1)
            })
        };
        let mut need: std::collections::BTreeMap<u32, f32> = std::collections::BTreeMap::new();
        // Measured as AutoFit Column Width measures (the UI's font when it supplies one).
        let mut measured: std::collections::HashMap<(StyleId, String), f32> = Default::default();
        // The stored cells looked at are capped, not the area: a sparse target as tall as the sheet
        // still widens for the numbers it holds. Spilled values count as the grid shows them.
        let mut budget = MAX_WIDEN_CELLS;
        for r in &targets {
            let spilled = sh.spill.range(r.start..=r.end).map(|(c, _)| *c).filter(|c| r.contains(*c));
            for c in sh.cells.iter_range(*r).map(|(c, _)| c).chain(spilled) {
                if budget == 0 {
                    break;
                }
                budget -= 1;
                if !matches!(sh.value_ref(c), Some(gridcraft_core::Value::Number(_)))
                    || sh.cols.get(&c.col).is_some_and(|i| i.custom || i.hidden)
                    || in_merge(c)
                {
                    continue;
                }
                let id = sh.style_id(c);
                let st = cx.wb.styles.get(id);
                if st.num_fmt.as_str() == "General" || st.align.shrink || st.align.h == HAlign::Fill {
                    continue;
                }
                let text = crate::display::cell_text(&cx.wb, sh, c);
                let exact = measured.len() < EXACT_TEXT_WIDTHS;
                let w = *measured.entry((id, text)).or_insert_with_key(|(_, t)| match &measure {
                    Some(m) => m(t, &st.font, exact),
                    None => approx_text_width(t, st.font.size, st.font.bold),
                });
                let w = w + 6.0 + st.align.indent as f32 * 9.0;
                let e = need.entry(c.col).or_insert(0.0);
                *e = e.max(w);
            }
        }
        let widen: Vec<(u32, f32)> = need.into_iter().filter(|&(c, w)| w > sh.col_width(c)).collect();
        let sh = cx.sheet_mut(sheet)?;
        for (c, w) in widen {
            sh.cols.entry(c).or_default().set_size(Some(w.ceil().min(1785.0)));
        }
        Ok(Json::Null)
    })
}

/// Adds or removes one decimal place in the number format (Increase/Decrease Decimal).
pub fn adjust_decimals(code: &str, value: &gridcraft_core::Value, delta: i32) -> String {
    if code == "General" {
        // Start from the displayed number of decimals.
        let text = value.as_f64().map(gridcraft_core::number_to_text).unwrap_or_default();
        let dec = text.split_once('.').map_or(0, |(_, d)| d.len()) as i32;
        let n = (dec + delta).max(0) as usize;
        return if n == 0 { "0".into() } else { format!("0.{}", "0".repeat(n)) };
    }
    let sections: Vec<String> = code
        .split(';')
        .map(|sec| {
            // Find the last digit placeholder run before any exponent / percent etc.
            let chars: Vec<char> = sec.chars().collect();
            let mut in_quote = false;
            let mut in_bracket = false;
            let mut last_digit = None;
            let mut point = None;
            for (i, c) in chars.iter().enumerate() {
                if *c == '"' {
                    in_quote = !in_quote;
                }
                if *c == '[' && !in_quote {
                    in_bracket = true;
                }
                if *c == ']' && !in_quote {
                    in_bracket = false;
                    continue;
                }
                if in_quote || in_bracket {
                    continue;
                }
                if matches!(c, '0' | '#' | '?') {
                    last_digit = Some(i);
                }
                if *c == '.' && point.is_none() {
                    point = Some(i);
                }
                if matches!(c, 'E' | 'e') {
                    break;
                }
            }
            let Some(ld) = last_digit else { return sec.to_string() };
            let mut out: Vec<char> = chars.clone();
            if delta > 0 {
                match point {
                    Some(_) => out.insert(ld + 1, '0'),
                    None => {
                        out.insert(ld + 1, '0');
                        out.insert(ld + 1, '.');
                    }
                }
            } else if let Some(pt) = point
                && ld > pt
            {
                out.remove(ld);
                if ld == pt + 1 {
                    out.remove(pt);
                }
            }
            out.into_iter().collect()
        })
        .collect();
    sections.join(";")
}

fn decimals(s: &mut Session, p: &Json, delta: i32) -> Result<Json> {
    let d = s.doc()?;
    let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
    let a = d.selection.active;
    let code = d.wb.styles.get(sh.style_id(a)).num_fmt.as_str().to_string();
    let new = adjust_decimals(&code, &sh.value(a), delta);
    set_fmt(s, p, &new)
}

pub use gridcraft_model::points_to_chars;

mod cell_styles;
mod sizes;

use cell_styles::cell_style;
pub use cell_styles::{CELL_STYLE_NAMES, builtin_cell_style};
use sizes::{EXACT_TEXT_WIDTHS, autofit_cols, autofit_rows, col_width, default_width, hide, row_height};
pub use sizes::{approx_text_width, chars_to_points};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_across_keeps_the_first_value_of_each_row() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2], [3, 4]]})).unwrap();
        s.execute("cell.set", json!({"cell": "D1", "input": "=SUM(A1:B2)"})).unwrap();
        s.execute("home.mergeAcross", json!({"range": "A1:B2"})).unwrap();
        let v = |s: &mut crate::Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap()["value"].clone();
        assert_eq!(v(&mut s, "B1"), Json::Null);
        assert_eq!(v(&mut s, "B2"), Json::Null);
        assert_eq!(v(&mut s, "D1"), json!(4.0));
    }

    #[test]
    fn the_default_symbol_reproduces_the_accounting_format() {
        assert_eq!(accounting_format("$"), ACCOUNTING);
    }

    #[test]
    fn decimal_steps() {
        let v = gridcraft_core::Value::Number(1.5);
        assert_eq!(adjust_decimals("General", &v, 1), "0.00");
        assert_eq!(adjust_decimals("General", &v, -1), "0");
        assert_eq!(adjust_decimals("0", &v, 1), "0.0");
        assert_eq!(adjust_decimals("0.00", &v, -1), "0.0");
        assert_eq!(adjust_decimals("0.0", &v, -1), "0");
        assert_eq!(adjust_decimals("#,##0.00;[Red]-#,##0.00", &v, 1), "#,##0.000;[Red]-#,##0.000");
        assert_eq!(adjust_decimals("0%", &v, 1), "0.0%");
    }

    fn col(s: &crate::Session, c: u32) -> (f32, bool) {
        let sh = s.active().unwrap().wb.active().unwrap();
        (sh.col_width(c), sh.cols.get(&c).is_some_and(|i| i.custom))
    }

    /// #1077: Increase Decimal widened the format but not the column, so the number turned into ####.
    #[test]
    fn increase_decimal_widens_a_column_nobody_sized() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "3.14159265"})).unwrap();
        let (default, _) = col(&s, 0);
        s.execute("home.increaseDecimal", json!({"range": "A1"})).unwrap();
        let (w, custom) = col(&s, 0);
        let text = s.execute("cell.get", json!({"cell": "A1"})).unwrap()["text"].as_str().unwrap().to_string();
        assert_eq!(text, "3.141592650");
        assert!(w > default, "the column widens for {text}: {w} vs {default}");
        assert!(w >= approx_text_width(&text, gridcraft_model::DEFAULT_FONT_SIZE, false), "and fits it");
        assert!(!custom, "it isn't a width set by hand, so it can widen again");
        s.execute("home.increaseDecimal", json!({"range": "A1"})).unwrap();
        assert!(col(&s, 0).0 > w, "one more decimal, a little wider again");
        let wide = col(&s, 0).0;
        s.execute("home.decreaseDecimal", json!({"range": "A1"})).unwrap();
        assert_eq!(col(&s, 0).0, wide, "fewer decimals don't narrow it");
        s.execute("edit.undo", json!({})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(col(&s, 0).0, w, "Undo takes back the format and the width in one step");
    }

    #[test]
    fn number_formats_keep_a_width_set_by_hand_and_general_numbers_round_instead() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [[1234567.891, 1234567.891, 1234567.891, 1234567.891]]})).unwrap();
        s.execute("home.columnWidth", json!({"cols": "A:A", "width": 40})).unwrap();
        assert_eq!(col(&s, 0), (40.0, true), "Column Width (and dragging the border) is a width set by hand");
        s.execute("home.hideColumns", json!({"cols": "D:D"})).unwrap();
        for a in ["A1", "B1", "D1"] {
            s.execute("home.comma", json!({"range": a})).unwrap();
        }
        s.execute("home.numberFormat", json!({"range": "C1", "format": "General"})).unwrap();
        let (default, _) = col(&s, 4);
        assert_eq!(col(&s, 0), (40.0, true), "a width set by hand stays: the cell shows ####, as in Excel");
        assert!(col(&s, 1).0 > default, "B widens for 1,234,567.89");
        assert_eq!(col(&s, 2).0, default, "General rounds to fit instead");
        assert_eq!(col(&s, 3).0, 0.0, "a hidden column stays hidden");
        // AutoFit makes a width set by hand automatic again; Wrap Text doesn't stop the widening.
        s.execute("home.autofitColumnWidth", json!({"cols": "A:A"})).unwrap();
        assert!(!col(&s, 0).1);
        s.execute("home.wrapText", json!({"range": "A1", "on": true})).unwrap();
        let fitted = col(&s, 0).0;
        s.execute("home.increaseDecimal", json!({"range": "A1"})).unwrap();
        s.execute("home.increaseDecimal", json!({"range": "A1"})).unwrap();
        assert!(col(&s, 0).0 > fitted, "after AutoFit, with Wrap Text, A widens again");
    }

    fn book() -> (crate::Session, f32) {
        let mut s = crate::Session::new();
        s.new_workbook();
        let (default, _) = col(&s, 0);
        (s, default)
    }

    /// Whole columns as tall as the sheet with two numbers: the cells are looked at, not the area.
    #[test]
    fn a_sparse_target_widens_for_the_numbers_it_holds() {
        let (mut s, default) = book();
        s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
        s.execute("cell.set", json!({"cell": "E1000000", "input": "1234567.891"})).unwrap();
        s.execute("home.comma", json!({"range": "A:E"})).unwrap();
        assert!(col(&s, 4).0 > default, "E widens for 1,234,567.89 a million rows down");
    }

    /// A spilled number counts as the grid shows it: G1's formula spills 1,234,567.891 into H1.
    #[test]
    fn a_spilled_number_widens_its_column() {
        let (mut s, default) = book();
        s.execute("cell.set", json!({"cell": "G1", "input": "=SEQUENCE(1,2,1,1234566.891)"})).unwrap();
        s.execute("home.numberFormat", json!({"range": "H1", "code": "#,##0.000"})).unwrap();
        assert!(col(&s, 7).0 > default, "H widens for the value it shows");
    }

    /// A merged area keeps its columns; the cell beside it widens.
    #[test]
    fn a_merged_area_keeps_its_columns() {
        let (mut s, default) = book();
        s.execute("range.setValues", json!({"range": "J1", "values": [[1234567.891, null, 1234567.891]]})).unwrap();
        s.execute("home.mergeCells", json!({"range": "J1:K1"})).unwrap();
        s.execute("home.comma", json!({"range": "J1:L1"})).unwrap();
        assert_eq!((col(&s, 9).0, col(&s, 10).0), (default, default), "the merged J1:K1 doesn't widen J or K");
        assert!(col(&s, 11).0 > default, "L does");
    }

    #[test]
    fn format_cells_widens_for_a_number_format_only() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [[1234567.891, 1234567.891]]})).unwrap();
        let (default, _) = col(&s, 0);
        s.execute("home.formatCells", json!({"range": "B1", "style": {"font": {"bold": true}}})).unwrap();
        assert_eq!(col(&s, 1).0, default, "no number format, no widening");
        s.execute("home.formatCells", json!({"range": "A1", "style": {"numFmt": "#,##0.000000"}})).unwrap();
        assert!(col(&s, 0).0 > default, "A widens for 1,234,567.891000, as Excel's Format Cells does");
        assert!(!col(&s, 0).1);
    }

    #[test]
    fn format_cells_takes_the_documented_keys() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "5"})).unwrap();
        s.execute("home.formatCells", json!({"range": "A1", "style": {"numFmt": "0.0", "borders": {"diagUp": {"style": "Thin"}}}})).unwrap();
        let st = &s.execute("cell.get", json!({"cell": "A1"})).unwrap()["style"];
        assert_eq!(st["num_fmt"], "0.0");
        assert_eq!(st["borders"]["diag_up"]["style"], "Thin");
        // The style's own snake_case keys keep working.
        s.execute("home.formatCells", json!({"range": "A1", "style": {"num_fmt": "0.00"}})).unwrap();
        assert_eq!(s.execute("cell.get", json!({"cell": "A1"})).unwrap()["style"]["num_fmt"], "0.00");
    }

    /// A table draws its header row bold; AutoFit measures that, not the cell's own plain font.
    #[test]
    fn autofit_measures_a_table_header_in_the_table_style_font() {
        let mut s = crate::Session::new();
        s.new_workbook();
        let heading = "Quarterly Revenue by Region";
        s.execute("range.setValues", json!({"range": "A1", "values": [[heading, heading], [1, 1]]})).unwrap();
        s.execute("insert.table", json!({"range": "A1:A2", "header": true})).unwrap();
        s.execute("home.autofitColumnWidth", json!({"cols": "A:B"})).unwrap();
        let sh = s.active().unwrap().wb.active().unwrap();
        let (table, plain) = (sh.col_width(0) - sh.filter_button_space(CellRef::new(0, 0)), sh.col_width(1));
        assert!(table > plain, "the bold table header is wider than the same plain text: {table} vs {plain}");
    }

    /// Outlined letters have no Font-group command; Format Cells' style JSON sets and clears them.
    #[test]
    fn format_cells_sets_outlined_letters() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
        s.execute("home.formatCells", json!({"range": "A1", "style": {"font": {"outline": true}}})).unwrap();
        assert_eq!(s.execute("cell.get", json!({"cell": "A1"})).unwrap()["style"]["font"]["outline"], true);
        s.execute("home.formatCells", json!({"range": "A1", "style": {"font": {"outline": false}}})).unwrap();
        assert_eq!(s.execute("cell.get", json!({"cell": "A1"})).unwrap()["style"]["font"]["outline"], false);
    }

    /// The Format Cells dialog sends the active cell's whole style to every selected cell, so a
    /// non-outlined active cell must clear outline on the others, as it does bold.
    #[test]
    fn format_cells_whole_style_clears_outline_on_the_selection() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "plain"})).unwrap();
        s.execute("cell.set", json!({"cell": "B1", "input": "hollow"})).unwrap();
        s.execute("home.formatCells", json!({"range": "B1", "style": {"font": {"outline": true, "bold": true}}})).unwrap();
        let style = s.execute("cell.get", json!({"cell": "A1"})).unwrap()["style"].clone();
        s.execute("home.formatCells", json!({"range": "A1:B1", "style": style})).unwrap();
        let font = s.execute("cell.get", json!({"cell": "B1"})).unwrap()["style"]["font"].clone();
        assert_eq!((font["bold"].clone(), font["outline"].clone()), (json!(false), json!(false)));
    }

    #[test]
    fn format_cells_warns_that_font_effects_are_not_drawn() {
        let mut s = crate::Session::new();
        s.new_workbook();
        let mut set = |font: Json| s.execute("home.formatCells", json!({"range": "A1", "style": {"font": font}})).unwrap();
        for effect in ["outline", "shadow", "condense", "extend"] {
            assert!(set(json!({effect: true}))["warnings"][0].is_string(), "{effect} on");
            assert!(set(json!({effect: true})).get("warnings").is_none(), "{effect} already on");
            assert!(set(json!({effect: false})).get("warnings").is_none(), "{effect} off");
        }
        assert!(set(json!({"bold": true})).get("warnings").is_none());
    }

    #[test]
    fn format_cells_whole_style_clears_font_effects_and_partial_patches_preserve_them() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "plain"})).unwrap();
        s.execute("cell.set", json!({"cell": "B1", "input": "effects"})).unwrap();
        let inspect = |s: &mut crate::Session, cell| s.execute("cell.get", json!({"cell": cell})).unwrap()["style"].clone();
        let effects = ["shadow", "condense", "extend"];
        s.execute("home.formatCells", json!({"range": "B1", "style": {"font": {"shadow": true, "condense": true, "extend": true}}})).unwrap();
        let complete = inspect(&mut s, "A1");

        // A patch may include every required font key and still intend to leave effects alone.
        let mut partial = complete["font"].clone();
        for effect in effects {
            partial.as_object_mut().unwrap().remove(effect);
        }
        s.execute("home.formatCells", json!({"range": "B1", "style": {"font": partial}})).unwrap();
        for effect in effects {
            assert_eq!(inspect(&mut s, "B1")["font"][effect], true, "{effect} in a partial patch");
        }

        s.execute("home.formatCells", json!({"range": "B1", "style": {"font": {"shadow": false}}})).unwrap();
        let font = inspect(&mut s, "B1")["font"].clone();
        assert_eq!(font["shadow"], false);
        assert_eq!(font["condense"], true);
        assert_eq!(font["extend"], true);
        s.execute("home.formatCells", json!({"range": "B1", "style": {"font": {"shadow": true}}})).unwrap();

        s.execute("home.formatCells", json!({"range": "A1:B1", "style": complete})).unwrap();
        let font = inspect(&mut s, "B1")["font"].clone();
        for effect in effects {
            assert_eq!(font[effect], false, "{effect} remains set after applying the copied whole style");
        }

        let xlsx = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
        let (reopened, _) = gridcraft_xlsx::read_xlsx(&xlsx).unwrap();
        let sheet = reopened.sheet(0).unwrap();
        let font = &reopened.styles.get(sheet.style_id(CellRef::new(0, 1))).font;
        assert_eq!((font.shadow, font.condense, font.extend), (false, false, false), "B1 after XLSX reopen");
    }

    #[test]
    fn arabic_vowel_and_direction_marks_add_no_width() {
        let plain = approx_text_width("محمد يدرس في المدرسة", 11.0, false);
        assert_eq!(approx_text_width("مُحَمَّد يَدْرُسُ فِي الْمَدْرَسَةِ", 11.0, false), plain);
        assert_eq!(approx_text_width("\u{200F}محمد يدرس في المدرسة\u{200C}", 11.0, false), plain);
        assert_eq!(approx_text_width("ب\u{0897}\u{0898}\u{089F}", 11.0, false), approx_text_width("ب", 11.0, false));
        assert!(approx_text_width("\u{08E2}", 11.0, false) > 0.0, "the disputed end of ayah is a visible sign");
    }

    #[test]
    fn arabic_text_fits_a_column_about_as_wide_as_latin_text_of_the_same_length() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["مُحَمَّد يَدْرُسُ فِي الْمَدْرَسَةِ", "Hello there in school"]]})).unwrap();
        s.execute("home.autofitColumnWidth", json!({"cols": "A:B"})).unwrap();
        let doc = s.doc().unwrap();
        let width = |c: u32| doc.wb.active().and_then(|sh| sh.cols.get(&c)).and_then(|e| e.size).unwrap();
        let ratio = width(0) / width(1);
        assert!((0.75..=1.15).contains(&ratio), "Arabic {} vs Latin {}", width(0), width(1));
    }

    #[test]
    fn autofit_of_many_separate_columns_fits_only_the_selected_ones() {
        let mut s = crate::Session::new();
        s.new_workbook();
        let long = "a much longer text than the others";
        // Columns A, C, E, G, I, K are selected (six runs), the ones between hold long text too.
        let row: Vec<_> = (0..11).map(|c| if c % 2 == 0 { json!("x") } else { json!(long) }).collect();
        s.execute("range.setValues", json!({"range": "A1", "values": [row]})).unwrap();
        s.execute("home.autofitColumnWidth", json!({"cols": "A:A,C:C,E:E,G:G,I:I,K:K"})).unwrap();
        let doc = s.doc().unwrap();
        let size = |c: u32| doc.wb.active().and_then(|sh| sh.cols.get(&c)).and_then(|e| e.size);
        assert!([0, 2, 4, 6, 8, 10].iter().all(|&c| size(c).is_some()));
        assert!([1, 3, 5, 7, 9].iter().all(|&c| size(c).is_none()));
    }

    #[test]
    fn arabic_word_ligatures_are_wider_than_letters() {
        let em = |t: &str| approx_text_width(t, 72.0, false) / 96.0;
        assert!(em("\u{FDFD}") > 8.0);
        assert!(em("\u{FDFA}") > 1.0);
        let honorifics = ['\u{FD40}', '\u{FD4B}', '\u{FD4C}', '\u{FD4F}', '\u{FDC8}', '\u{FDCF}', '\u{FDFE}', '\u{FDFF}'];
        for honorific in honorifics.into_iter().chain(['\u{FBC3}', '\u{FBD2}', '\u{FD90}', '\u{FD91}']) {
            assert!(em(&honorific.to_string()) > 1.0, "U+{:04X}", u32::from(honorific));
        }
        assert!(em("ب") < 0.6);
    }

    #[test]
    fn arabic_digits_are_as_wide_as_ascii_digits_and_punctuation_as_a_letter() {
        let width = |t: &str| approx_text_width(t, 11.0, false);
        assert_eq!(width("١٢٣"), width("123"));
        assert_eq!(width("۴۵۶"), width("456"));
        assert_eq!(width("،؟"), width("بب"));
    }

    #[test]
    fn cjk_text_keeps_a_full_em_per_character() {
        assert_eq!(approx_text_width("中文", 12.0, false), 2.0 * 12.0 * 96.0 / 72.0);
    }

    #[test]
    fn width_units() {
        assert_eq!(chars_to_points(8.43), 64.0);
        assert!((points_to_chars(64.0) - 8.43).abs() < 0.01);
    }

    #[test]
    fn a_solid_fill_patch_clears_an_existing_gradient() {
        use gridcraft_model::{Color, Fill, GradientKind, GradientStop, PatternType};
        let mut s = crate::Session::new();
        s.new_workbook();
        let gradient = Fill::gradient(
            GradientKind::Linear { degree: 90.0 },
            vec![GradientStop { position: 0.0, color: Color::Rgb(0xFF0000) }, GradientStop { position: 1.0, color: Color::Rgb(0x0000FF) }],
        );
        s.execute("home.formatCells", json!({"range": "A1", "style": {"fill": gradient}})).unwrap();
        s.execute("home.formatCells", json!({"range": "A1", "style": {"fill": Fill::solid(Color::Rgb(0x00FF00))}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A1"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert_eq!(fill.pattern, PatternType::Solid);
        assert!(fill.gradient.is_none());
    }

    #[test]
    fn partial_fill_patches_default_omitted_fields() {
        use gridcraft_model::{Color, Fill, PatternType};
        let mut s = crate::Session::new();
        s.new_workbook();

        // Solid with pattern + fg, but no bg (the natural Format Cells payload).
        s.execute("home.formatCells", json!({"range": "A1", "style": {"fill": {"pattern": "Solid", "fg": {"Rgb": 16711680}}}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A1"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert_eq!(fill.pattern, PatternType::Solid);
        assert_eq!(fill.fg, Color::Rgb(0xFF0000));
        assert_eq!(fill.bg, Color::Auto);

        // A partial patch keeps what it doesn't name: `fg` alone must not clear a fill's pattern
        // or its background (it used to start from the default fill and hide the cell).
        s.execute("home.formatCells", json!({"range": "A1", "style": {"fill": {"bg": {"Rgb": 16777215}}}})).unwrap();
        s.execute("home.formatCells", json!({"range": "A1", "style": {"fill": {"fg": {"Rgb": 65280}}}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A1"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert_eq!((fill.pattern, fill.fg, fill.bg), (PatternType::Solid, Color::Rgb(0x00FF00), Color::Rgb(0xFFFFFF)));
        s.execute(
            "home.formatCells",
            json!({"range": "A3", "style": {"fill": {"pattern": "LightGrid", "fg": {"Rgb": 16711680}, "bg": {"Rgb": 16777215}}}}),
        )
        .unwrap();
        s.execute("home.formatCells", json!({"range": "A3", "style": {"fill": {"fg": {"Rgb": 255}}}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A3"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert_eq!((fill.pattern, fill.fg, fill.bg), (PatternType::LightGrid, Color::Rgb(0x0000FF), Color::Rgb(0xFFFFFF)));

        // A gradient with only `gradient`; pattern/fg/bg come from the default fill.
        let gradient = json!({"fill": {"gradient": {
            "kind": {"Linear": {"degree": 90.0}},
            "stops": [{"position": 0.0, "color": {"Rgb": 16711680}}, {"position": 1.0, "color": {"Rgb": 255}}]
        }}});
        s.execute("home.formatCells", json!({"range": "A2", "style": gradient})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A2"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert!(fill.gradient.is_some());
        assert_eq!(fill.pattern, PatternType::None);

        // A patch that names no fill type keeps the gradient: `fg` is automatic on a gradient, so
        // it must not flatten the cell into an invisible fill.
        s.execute("home.formatCells", json!({"range": "A2", "style": {"fill": {"fg": {"Rgb": 65280}}}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A2"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert!(fill.gradient.is_some(), "an fg-only patch keeps the gradient");
        // A `bg`-only patch names no fill type either, so it keeps the gradient too.
        s.execute("home.formatCells", json!({"range": "A2", "style": {"fill": {"bg": {"Rgb": 255}}}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A2"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert!(fill.gradient.is_some(), "a bg-only patch keeps the gradient");

        // A partial solid still replaces (clears) an existing gradient.
        s.execute("home.formatCells", json!({"range": "A2", "style": {"fill": {"pattern": "Solid", "fg": {"Rgb": 65280}}}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A2"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert_eq!(fill.pattern, PatternType::Solid);
        assert!(fill.gradient.is_none());
    }

    /// Switching a patterned RGB fill to a typed `Theme` fill used to deep-merge the whole fill:
    /// the old `{"Rgb": …}` object kept its keys beside the new `{"Theme": …}` one, which is no
    /// valid `Color`, so the patch was skipped and the old fill stayed.
    #[test]
    fn a_typed_fill_patch_replaces_the_previous_colour_variant() {
        use gridcraft_model::{Color, Fill, PatternType};
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute(
            "home.formatCells",
            json!({"range": "A1", "style": {"fill": {"pattern": "LightGrid", "fg": {"Rgb": 16711680}, "bg": {"Rgb": 16777215}}}}),
        )
        .unwrap();
        let solid: serde_json::Value = serde_json::to_value(Fill::solid(Color::Theme(4, 0))).unwrap();
        s.execute("home.formatCells", json!({"range": "A1", "style": {"fill": solid}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A1"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert_eq!(fill.pattern, PatternType::Solid);
        assert_eq!(fill.fg, Color::Theme(4, 0));
        assert_eq!(fill.bg, Color::Auto);
        assert!(fill.gradient.is_none());
    }

    /// A fill-only patch applied to two distinct source styles parses its gradient once and
    /// clones the shared handle into both derived styles.
    #[test]
    fn a_fill_only_patch_shares_one_gradient_across_distinct_styles() {
        use gridcraft_core::CellRef;
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1:B1", "values": [[1, 2]]})).unwrap();
        s.execute("home.formatCells", json!({"range": "A1", "style": {"numFmt": "0.0"}})).unwrap();
        s.execute("home.formatCells", json!({"range": "B1", "style": {"numFmt": "0.00"}})).unwrap();
        let gradient = json!({"fill": {"gradient": {
            "kind": {"Linear": {"degree": 90.0}},
            "stops": [{"position": 0.0, "color": {"Rgb": 16711680}}, {"position": 1.0, "color": {"Rgb": 255}}]
        }}});
        s.execute("home.formatCells", json!({"range": "A1:B1", "style": gradient})).unwrap();
        let d = s.doc().unwrap();
        let sh = d.wb.sheet(0).unwrap();
        let (a, b) = (sh.style_id(CellRef::new(0, 0)), sh.style_id(CellRef::new(0, 1)));
        let sa = d.wb.styles.get(a);
        let sb = d.wb.styles.get(b);
        assert_ne!(sa.num_fmt, sb.num_fmt, "the two destinations keep distinct number formats");
        let ga = sa.fill.gradient.as_ref().expect("A1 gradient");
        let gb = sb.fill.gradient.as_ref().expect("B1 gradient");
        assert!(ga.ptr_eq(gb), "both styles share one parsed gradient handle");
    }

    /// A font-only patch on cells that share a large imported gradient leaves that gradient out
    /// of the per-style JSON round trip: serializing, parsing and normalizing its stops per
    /// destination style would dominate an unrelated formatting edit.
    #[test]
    #[allow(clippy::disallowed_methods)] // native-only timing test: the clock is read off wasm
    fn a_font_patch_skips_a_large_shared_gradient_round_trip() {
        use gridcraft_core::CellRef;
        use gridcraft_model::{GradientKind, GradientStop};
        let mut s = crate::Session::new();
        s.new_workbook();
        const CELLS: u32 = 100;
        const STOPS: usize = 4000;
        // Distinct source styles for every cell.
        for col in 0..CELLS {
            let cell = CellRef::new(0, col).a1();
            s.execute("home.formatCells", json!({"range": cell, "style": {"font": {"color": {"Rgb": 0x010000u32 + col}}}})).unwrap();
        }
        let stops: Vec<GradientStop> =
            (0..STOPS).map(|i| GradientStop { position: i as f64 / (STOPS - 1) as f64, color: Color::Rgb(0x010000 + i as u32) }).collect();
        let gradient = Fill::gradient(GradientKind::Linear { degree: 90.0 }, stops);
        let range = format!("A1:{}", CellRef::new(0, CELLS - 1).a1());
        s.execute("home.formatCells", json!({"range": range, "style": {"fill": gradient}})).unwrap();
        let original = {
            let d = s.doc().unwrap();
            let sh = d.wb.sheet(0).unwrap();
            d.wb.styles.get(sh.style_id(CellRef::new(0, 0))).fill.gradient.clone().expect("A1 gradient")
        };
        let start = std::time::Instant::now();
        s.execute("home.formatCells", json!({"range": range, "style": {"font": {"bold": true}}})).unwrap();
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(2), "the font patch round-tripped the gradient per style: {took:?}");
        let d = s.doc().unwrap();
        let sh = d.wb.sheet(0).unwrap();
        for col in 0..CELLS {
            let style = d.wb.styles.get(sh.style_id(CellRef::new(0, col)));
            let gradient = style.fill.gradient.as_ref().expect("the gradient survives the font patch");
            assert!(gradient.ptr_eq(&original), "A1:{} keeps the shared gradient handle", CellRef::new(0, col).a1());
            assert!(style.font.bold);
        }
    }

    /// A colour-only patch names no fill type, so it keeps the pattern and the unnamed colour but
    /// must still replace a named `Color` variant object instead of deep-merging beside it.
    #[test]
    fn a_colour_only_patch_replaces_the_previous_colour_variant() {
        use gridcraft_model::{Color, Fill, PatternType};
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute(
            "home.formatCells",
            json!({"range": "A1", "style": {"fill": {"pattern": "Solid", "fg": {"Rgb": 16711680}, "bg": {"Rgb": 16777215}}}}),
        )
        .unwrap();
        s.execute("home.formatCells", json!({"range": "A1", "style": {"fill": {"fg": {"Theme": [4, 0]}}}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A1"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert_eq!((fill.pattern, fill.fg, fill.bg), (PatternType::Solid, Color::Theme(4, 0), Color::Rgb(0xFFFFFF)));
        s.execute("home.formatCells", json!({"range": "A1", "style": {"fill": {"bg": {"Theme": [5, 250]}}}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A1"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert_eq!((fill.pattern, fill.fg, fill.bg), (PatternType::Solid, Color::Theme(4, 0), Color::Theme(5, 250)));
    }

    /// A pattern-only patch on a non-gradient fill changes the pattern and keeps each cell's
    /// colours; a named colour replaces the old variant object instead of deep-merging beside it.
    #[test]
    fn a_pattern_patch_keeps_the_colours_it_does_not_name() {
        use gridcraft_model::{Color, Fill, PatternType};
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute(
            "home.formatCells",
            json!({"range": "A1", "style": {"fill": {"pattern": "LightGrid", "fg": {"Rgb": 16711680}, "bg": {"Rgb": 16777215}}}}),
        )
        .unwrap();
        s.execute("home.formatCells", json!({"range": "A1", "style": {"fill": {"pattern": "Solid"}}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A1"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert_eq!((fill.pattern, fill.fg, fill.bg), (PatternType::Solid, Color::Rgb(0xFF0000), Color::Rgb(0xFFFFFF)));

        // Naming a foreground replaces the variant cleanly and keeps the unnamed background.
        s.execute("home.formatCells", json!({"range": "A1", "style": {"fill": {"pattern": "Solid", "fg": {"Theme": [4, 0]}}}})).unwrap();
        let got = s.execute("cell.get", json!({"cell": "A1"})).unwrap();
        let fill: Fill = serde_json::from_value(got["style"]["fill"].clone()).unwrap();
        assert_eq!((fill.pattern, fill.fg, fill.bg), (PatternType::Solid, Color::Theme(4, 0), Color::Rgb(0xFFFFFF)));
    }
}
