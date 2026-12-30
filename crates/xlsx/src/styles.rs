//! `styles.xml`: reading cell formats and differential formats into model styles, and writing
//! the workbook's style table.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use gridcraft_model::style::{DxfStated, Protection};
use gridcraft_model::{
    Alignment, BorderLine, BorderStyle, Borders, Color, Fill, Font, GradientFill, GradientKind, GradientStop, HAlign, NumFmt, PatternType,
    ReadingOrder, Style, Underline, VAlign, VertAlign, Workbook,
};

use crate::IoError;
use crate::tables::{INDEXED, builtin_format, builtin_id};
use crate::xml::{El, esc_attr, num};

// ---------------------------------------------------------------- reading

/// Longest font name kept, in characters (Excel's own limit is 31).
pub const MAX_FONT_NAME_CHARS: usize = 255;

/// Styles read from a file.
#[derive(Debug, Default)]
pub struct StylesIn {
    /// Cell formats (`cellXfs`) in file order.
    pub xfs: Vec<Style>,
    /// Differential formats (`dxfs`) in file order.
    pub dxfs: Vec<Style>,
    pub palette: Vec<u32>,
    /// Named cell styles (`cellStyles` with their `cellStyleXfs`).
    pub named: Vec<(String, Style)>,
    /// Custom number formats (`numFmts`) by id.
    pub num_fmts: HashMap<u32, String>,
}

pub fn read_color(e: &El, palette: &[u32]) -> Color {
    if e.flag("auto", false) {
        return Color::Auto;
    }
    if let Some(rgb) = e.attr("rgb") {
        return Color::from_hex(rgb).unwrap_or(Color::Auto);
    }
    if let Some(t) = e.attr_u32("theme") {
        if t > 11 {
            return Color::Auto;
        }
        // Excel writes long tints (e.g. 0.399975585...); the model stores thousandths. The
        // difference is below 0.0005 and does not change the rendered colour.
        let tint = e.attr_f64("tint").map(|v| (v * 1000.0).round().clamp(-1000.0, 1000.0) as i16).unwrap_or(0);
        return Color::Theme(t as u8, tint);
    }
    if let Some(i) = e.attr_u32("indexed") {
        return palette.get(i as usize).map(|&c| Color::Rgb(c)).unwrap_or(Color::Auto);
    }
    Color::Auto
}

fn opt_color(e: Option<&El>, palette: &[u32]) -> Color {
    e.map(|e| read_color(e, palette)).unwrap_or(Color::Auto)
}

const DEFAULT_FONT_FAMILY: u8 = 2;
const MAX_FONT_FAMILY: u8 = 14;

pub fn read_font(e: &El, palette: &[u32]) -> Font {
    model_font(&craft_xlsx::Font::read(&crate::chart::to_craft_el(e)), palette)
}

/// The format reader owns SpreadsheetML spelling and presence; the app owns its font limits,
/// palette and theme defaults, and conversion to the model's enums.
fn model_font(f: &craft_xlsx::Font, palette: &[u32]) -> Font {
    let def = Font::default();
    let color = match f.color.map(|c| (c.source, c.tint)) {
        Some((craft_xlsx::ColorSource::Theme(t), tint)) if t <= 11 => Color::Theme(t as u8, (tint * 1000.0).round().clamp(-1000.0, 1000.0) as i16),
        Some((craft_xlsx::ColorSource::Rgb(v), _)) => Color::Rgb(v & 0xFF_FFFF),
        Some((craft_xlsx::ColorSource::Indexed(i), _)) => palette.get(i as usize).copied().map(Color::Rgb).unwrap_or(Color::Auto),
        _ => Color::Auto,
    };
    Font {
        name: f.name.as_ref().map(|n| n.chars().take(MAX_FONT_NAME_CHARS).collect()).unwrap_or(def.name),
        size: f.size.map(|s| s.clamp(1.0, 409.0) as f32).unwrap_or(def.size),
        bold: f.bold == Some(true),
        italic: f.italic == Some(true),
        strike: f.strike == Some(true),
        outline: f.outline == Some(true),
        shadow: f.shadow == Some(true),
        condense: f.condense == Some(true),
        extend: f.extend == Some(true),
        underline: match f.underline {
            Some(craft_xlsx::Underline::Single) => Underline::Single,
            Some(craft_xlsx::Underline::Double) => Underline::Double,
            Some(craft_xlsx::Underline::SingleAccounting) => Underline::SingleAccounting,
            Some(craft_xlsx::Underline::DoubleAccounting) => Underline::DoubleAccounting,
            _ => Underline::None,
        },
        vert: match f.vert_align {
            Some(craft_xlsx::Script::Superscript) => VertAlign::Superscript,
            Some(craft_xlsx::Script::Subscript) => VertAlign::Subscript,
            _ => VertAlign::Baseline,
        },
        charset: f.charset.and_then(|v| u8::try_from(v).ok()),
        family: f.family.and_then(|v| u8::try_from(v).ok()).filter(|v| *v <= MAX_FONT_FAMILY && *v != DEFAULT_FONT_FAMILY),
        minor: f.scheme == Some(craft_xlsx::FontScheme::Minor),
        // Text 1 (dk1) is what automatic font colour means in practice.
        color: if color == Color::Theme(1, 0) { Color::Auto } else { color },
    }
}

fn pattern_from(s: &str) -> PatternType {
    match s {
        "solid" => PatternType::Solid,
        "mediumGray" => PatternType::Gray50,
        "darkGray" => PatternType::Gray75,
        "lightGray" => PatternType::Gray25,
        "gray125" => PatternType::Gray125,
        "gray0625" => PatternType::Gray0625,
        "darkHorizontal" => PatternType::DarkHorizontal,
        "darkVertical" => PatternType::DarkVertical,
        "darkDown" => PatternType::DarkDown,
        "darkUp" => PatternType::DarkUp,
        "darkGrid" => PatternType::DarkGrid,
        "darkTrellis" => PatternType::DarkTrellis,
        "lightHorizontal" => PatternType::LightHorizontal,
        "lightVertical" => PatternType::LightVertical,
        "lightDown" => PatternType::LightDown,
        "lightUp" => PatternType::LightUp,
        "lightGrid" => PatternType::LightGrid,
        "lightTrellis" => PatternType::LightTrellis,
        _ => PatternType::None,
    }
}

fn pattern_name(p: PatternType) -> &'static str {
    match p {
        PatternType::None => "none",
        PatternType::Solid => "solid",
        PatternType::Gray50 => "mediumGray",
        PatternType::Gray75 => "darkGray",
        PatternType::Gray25 => "lightGray",
        PatternType::Gray125 => "gray125",
        PatternType::Gray0625 => "gray0625",
        PatternType::DarkHorizontal => "darkHorizontal",
        PatternType::DarkVertical => "darkVertical",
        PatternType::DarkDown => "darkDown",
        PatternType::DarkUp => "darkUp",
        PatternType::DarkGrid => "darkGrid",
        PatternType::DarkTrellis => "darkTrellis",
        PatternType::LightHorizontal => "lightHorizontal",
        PatternType::LightVertical => "lightVertical",
        PatternType::LightDown => "lightDown",
        PatternType::LightUp => "lightUp",
        PatternType::LightGrid => "lightGrid",
        PatternType::LightTrellis => "lightTrellis",
    }
}

/// A `<gradientFill>` with all its stops. A stop without a colour element is skipped; a gradient
/// with no stops at all is kept, because the schema allows it and its geometry must round-trip.
fn read_gradient_fill(g: &El, palette: &[u32]) -> GradientFill {
    let kind = match g.attr("type").unwrap_or("linear") {
        // Excel writes its default (corner) path gradient as `type="path"` with no convergence
        // attributes. OOXML defaults those to 0.0; do not substitute 0.5 here, or the gradient
        // would change from corner to centre.
        "path" => GradientKind::Path {
            left: g.attr_f64("left").unwrap_or(0.0),
            right: g.attr_f64("right").unwrap_or(0.0),
            top: g.attr_f64("top").unwrap_or(0.0),
            bottom: g.attr_f64("bottom").unwrap_or(0.0),
        },
        _ => GradientKind::Linear { degree: g.attr_f64("degree").unwrap_or(0.0) },
    };
    let stops: Vec<GradientStop> = g
        .kids("stop")
        .filter_map(|s| {
            let color = s.child("color").map(|c| read_color(c, palette))?;
            Some(GradientStop { position: s.attr_f64("position").unwrap_or(0.0), color })
        })
        .collect();
    GradientFill::new(kind, stops)
}

/// A `<fill>`. In differential formats a solid fill's colour is the *background* colour and the
/// pattern type may be omitted.
pub fn read_fill(e: &El, palette: &[u32], dxf: bool) -> Fill {
    if let Some(p) = e.child("patternFill") {
        let fg = opt_color(p.child("fgColor"), palette);
        let bg = opt_color(p.child("bgColor"), palette);
        let pt = p.attr("patternType");
        if dxf && (pt.is_none() || pt == Some("solid")) {
            let c = if bg != Color::Auto { bg } else { fg };
            if c == Color::Auto && pt.is_none() {
                return Fill::default();
            }
            return Fill::solid(c);
        }
        let pattern = pattern_from(pt.unwrap_or("none"));
        if pattern == PatternType::None {
            return Fill::default();
        }
        return Fill { pattern, fg, bg, gradient: None };
    }
    if let Some(g) = e.child("gradientFill") {
        let gradient = read_gradient_fill(g, palette);
        return Fill { pattern: PatternType::None, fg: Color::Auto, bg: Color::Auto, gradient: Some(gradient.into()) };
    }
    Fill::default()
}

fn border_style(s: &str) -> BorderStyle {
    match s {
        "thin" => BorderStyle::Thin,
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
        "mediumDashDotDot" => BorderStyle::MediumDashDotDot,
        "slantDashDot" => BorderStyle::SlantDashDot,
        _ => BorderStyle::None,
    }
}

fn border_style_name(s: BorderStyle) -> &'static str {
    match s {
        BorderStyle::None => "none",
        BorderStyle::Thin => "thin",
        BorderStyle::Medium => "medium",
        BorderStyle::Thick => "thick",
        BorderStyle::Dashed => "dashed",
        BorderStyle::Dotted => "dotted",
        BorderStyle::Double => "double",
        BorderStyle::Hair => "hair",
        BorderStyle::MediumDashed => "mediumDashed",
        BorderStyle::DashDot => "dashDot",
        BorderStyle::MediumDashDot => "mediumDashDot",
        BorderStyle::DashDotDot => "dashDotDot",
        BorderStyle::MediumDashDotDot => "mediumDashDotDot",
        BorderStyle::SlantDashDot => "slantDashDot",
    }
}

fn read_line(e: Option<&El>, palette: &[u32]) -> BorderLine {
    let Some(e) = e else { return BorderLine::default() };
    let style = border_style(e.attr("style").unwrap_or("none"));
    if style == BorderStyle::None {
        return BorderLine::default();
    }
    BorderLine { style, color: opt_color(e.child("color"), palette) }
}

pub fn read_border(e: &El, palette: &[u32]) -> Borders {
    let diag = read_line(e.child("diagonal"), palette);
    Borders {
        left: read_line(e.child("left").or_else(|| e.child("start")), palette),
        right: read_line(e.child("right").or_else(|| e.child("end")), palette),
        top: read_line(e.child("top"), palette),
        bottom: read_line(e.child("bottom"), palette),
        diag_down: if e.flag("diagonalDown", false) { diag } else { BorderLine::default() },
        diag_up: if e.flag("diagonalUp", false) { diag } else { BorderLine::default() },
    }
}

fn read_alignment(a: &El) -> Alignment {
    let mut al = Alignment {
        h: match a.attr("horizontal").unwrap_or("general") {
            "left" => HAlign::Left,
            "center" => HAlign::Center,
            "right" => HAlign::Right,
            "fill" => HAlign::Fill,
            "justify" => HAlign::Justify,
            "centerContinuous" => HAlign::CenterAcross,
            "distributed" => HAlign::Distributed,
            _ => HAlign::General,
        },
        v: match a.attr("vertical").unwrap_or("bottom") {
            "top" => VAlign::Top,
            "center" => VAlign::Center,
            "justify" => VAlign::Justify,
            "distributed" => VAlign::Distributed,
            _ => VAlign::Bottom,
        },
        wrap: a.flag("wrapText", false),
        shrink: a.flag("shrinkToFit", false),
        indent: a.attr_u32("indent").unwrap_or(0).min(250) as u8,
        rotation: 0,
        reading_order: match a.attr_u32("readingOrder") {
            Some(0) => Some(ReadingOrder::Context),
            Some(1) => Some(ReadingOrder::LeftToRight),
            Some(2) => Some(ReadingOrder::RightToLeft),
            _ => None,
        },
        padding: [None; 4],
    };
    if let Some(r) = a.attr_i64("textRotation") {
        al.rotation = match r {
            0..=90 => r as i16,
            91..=180 => -((r - 90) as i16),
            255 => 255,
            _ => 0,
        };
    }
    al
}

fn read_protection(p: &El) -> Protection {
    Protection { locked: p.flag("locked", true), hidden: p.flag("hidden", false) }
}

/// A number format by id. Custom formats are built once and shared (`NumFmt` is an `Arc`), so
/// many cell formats naming one long code don't each copy it.
fn num_fmt_code(id: u32, custom: &HashMap<u32, NumFmt>) -> NumFmt {
    if let Some(c) = custom.get(&id) {
        return c.clone();
    }
    NumFmt::new(builtin_format(id).unwrap_or("General"))
}

fn read_xf(xf: &El, fonts: &[Font], fills: &[Fill], borders: &[Borders], fmts: &HashMap<u32, NumFmt>, checkboxes: &[bool]) -> Style {
    let mut s = Style::default();
    if let Some(f) = xf.attr_u32("fontId").and_then(|i| fonts.get(i as usize)) {
        s.font = f.clone();
    } else if let Some(f) = fonts.first() {
        s.font = f.clone();
    }
    if let Some(f) = xf.attr_u32("fillId").and_then(|i| fills.get(i as usize)) {
        s.fill = f.clone();
    }
    if let Some(b) = xf.attr_u32("borderId").and_then(|i| borders.get(i as usize)) {
        s.borders = *b;
    }
    let num_fmt_id = xf.attr_u32("numFmtId").unwrap_or(0);
    s.num_fmt = fmts
        .get(&num_fmt_id)
        .cloned()
        .unwrap_or_else(|| NumFmt::new(builtin_format(num_fmt_id).unwrap_or("General")).with_xlsx_builtin_id(num_fmt_id));
    // A checkbox cell control (Insert › Checkbox) is a feature-property-bag complement on the xf.
    if crate::feature_bags::xf_is_checkbox(xf, checkboxes) {
        s.num_fmt = NumFmt::new("checkbox");
    }
    if let Some(a) = xf.child("alignment") {
        s.align = read_alignment(a);
    }
    if let Some(p) = xf.child("protection") {
        s.protection = read_protection(p);
    }
    s
}

/// `checkboxes`: for each `xfComplement` index, whether it is a checkbox (see
/// [`crate::feature_bags::checkbox_complements`]); empty when the file has no feature property bags.
/// `minor_font`: the theme's body font, which fonts with `<scheme val="minor"/>` follow.
pub fn read_styles(root: &El, checkboxes: &[bool], minor_font: &str) -> StylesIn {
    let mut palette: Vec<u32> = INDEXED.to_vec();
    if let Some(ix) = root.path(&["colors", "indexedColors"]) {
        let custom: Vec<u32> = ix
            .kids("rgbColor")
            .map(|c| match read_color(c, &INDEXED) {
                Color::Rgb(v) => v,
                _ => 0,
            })
            .collect();
        if !custom.is_empty() {
            palette = custom;
        }
    }
    let mut fmts = HashMap::new();
    if let Some(n) = root.child("numFmts") {
        for f in n.kids("numFmt") {
            if let (Some(id), Some(code)) = (f.attr_u32("numFmtId"), f.attr("formatCode")) {
                fmts.insert(id, code.to_string());
            }
        }
    }
    // One shared `NumFmt` per custom id a cell format or differential format refers to (`NumFmt`
    // is an `Arc`); declared but unused codes get no second copy.
    let mut used: HashSet<u32> = HashSet::new();
    for list in ["cellXfs", "cellStyleXfs"] {
        if let Some(x) = root.child(list) {
            used.extend(x.kids("xf").map(|xf| xf.attr_u32("numFmtId").unwrap_or(0)));
        }
    }
    if let Some(d) = root.child("dxfs") {
        used.extend(
            d.kids("dxf").filter_map(|x| x.child("numFmt")).filter(|n| n.attr("formatCode").is_none()).filter_map(|n| n.attr_u32("numFmtId")),
        );
    }
    let shared_fmts: HashMap<u32, NumFmt> = fmts.iter().filter(|(id, _)| used.contains(id)).map(|(&id, code)| (id, NumFmt::new(code))).collect();
    // The scheme link only means something on a font in the body face; elsewhere it stays as a new font has it.
    let body_font = |e: &El| {
        let mut f = read_font(e, &palette);
        f.minor |= f.name != minor_font;
        f
    };
    let fonts: Vec<Font> = root.child("fonts").map(|f| f.kids("font").map(body_font).collect()).unwrap_or_default();
    let fills: Vec<Fill> = root.child("fills").map(|f| f.kids("fill").map(|e| read_fill(e, &palette, false)).collect()).unwrap_or_default();
    let borders: Vec<Borders> = root.child("borders").map(|f| f.kids("border").map(|e| read_border(e, &palette)).collect()).unwrap_or_default();
    let xfs = root
        .child("cellXfs")
        .map(|x| x.kids("xf").map(|xf| read_xf(xf, &fonts, &fills, &borders, &shared_fmts, checkboxes)).collect())
        .unwrap_or_default();
    let style_xfs: Vec<Style> = root
        .child("cellStyleXfs")
        .map(|x| x.kids("xf").map(|xf| read_xf(xf, &fonts, &fills, &borders, &shared_fmts, &[])).collect())
        .unwrap_or_default();
    let mut named = Vec::new();
    if let Some(cs) = root.child("cellStyles") {
        for c in cs.kids("cellStyle") {
            if let (Some(name), Some(s)) = (c.attr("name"), c.attr_u32("xfId").and_then(|i| style_xfs.get(i as usize)))
                && name != "Normal"
            {
                named.push((name.to_string(), s.clone()));
            }
        }
    }
    // Inline dxf format codes are interned: a code repeated by many dxfs is one allocation.
    let mut inline_fmts = HashMap::new();
    let dxfs: Vec<_> =
        root.child("dxfs").map(|d| d.kids("dxf").map(|x| read_dxf(x, &palette, &shared_fmts, &mut inline_fmts)).collect()).unwrap_or_default();
    StylesIn { xfs, dxfs, palette, named, num_fmts: fmts }
}

/// One differential format (`dxf`): the style it sets over a cell's own.
fn read_dxf<'a>(x: &'a El, palette: &[u32], fmts: &HashMap<u32, NumFmt>, inline_fmts: &mut HashMap<&'a str, NumFmt>) -> Style {
    let mut s = Style::default();
    if let Some(e) = x.child("font") {
        let shared = craft_xlsx::Font::read(&crate::chart::to_craft_el(e));
        let f = model_font(&shared, palette);
        // Differential fonts rarely name a face; unless stated, keep the default face and size.
        let has_size = shared.size.is_some();
        let has_name = shared.name.is_some();
        let name = if has_name { f.name.clone() } else { s.font.name.clone() };
        let size = if has_size { f.size } else { s.font.size };
        let def = Font::default();
        let st = &mut s.dxf_stated;
        st.bold = shared.bold == Some(false);
        st.italic = shared.italic == Some(false);
        st.strike = shared.strike == Some(false);
        st.outline = shared.outline == Some(false);
        st.shadow = shared.shadow == Some(false);
        st.condense = shared.condense == Some(false);
        st.extend = shared.extend == Some(false);
        st.underline = shared.underline == Some(craft_xlsx::Underline::None);
        st.size = has_size && size == def.size;
        st.name = has_name && name == def.name;
        // Keep the model's raw scheme statement, including a spelling it does not interpret.
        st.scheme = e.child_val("scheme").map(str::to_string);
        // A differential font's scheme is in `dxf_stated`.
        s.font = Font { name, size, minor: s.font.minor, ..f };
    }
    if let Some(n) = x.child("numFmt") {
        if let Some(code) = n.attr("formatCode") {
            s.num_fmt = inline_fmts.entry(code).or_insert_with(|| NumFmt::new(code)).clone();
        } else if let Some(id) = n.attr_u32("numFmtId") {
            s.num_fmt = num_fmt_code(id, fmts);
        }
    }
    if let Some(f) = x.child("fill") {
        s.fill = read_fill(f, palette, true);
    }
    if let Some(b) = x.child("border") {
        s.borders = read_border(b, palette);
    }
    if let Some(a) = x.child("alignment") {
        s.align = read_alignment(a);
    }
    if let Some(p) = x.child("protection") {
        s.protection = read_protection(p);
        s.dxf_stated.protection = s.protection == Protection::default();
    }
    s
}

/// An inline Excel 2010 `x14:dxf` differential format, resolving `numFmtId` against `cx.num_fmts`.
pub fn read_x14_dxf(x: &El, palette: &[u32], fmts: &HashMap<u32, String>) -> Style {
    let shared: HashMap<u32, NumFmt> =
        x.child("numFmt").and_then(|n| n.attr_u32("numFmtId")).and_then(|id| fmts.get(&id).map(|c| (id, NumFmt::new(c)))).into_iter().collect();
    let mut inline_fmts = HashMap::new();
    read_dxf(x, palette, &shared, &mut inline_fmts)
}

// ---------------------------------------------------------------- writing

pub fn color_attrs(c: &Color) -> String {
    match *c {
        Color::Auto => "auto=\"1\"".into(),
        Color::Rgb(v) => format!("rgb=\"FF{:06X}\"", v & 0xFFFFFF),
        Color::Theme(i, t) => {
            if t == 0 {
                format!("theme=\"{i}\"")
            } else {
                format!("theme=\"{i}\" tint=\"{}\"", num(t as f64 / 1000.0))
            }
        }
    }
}

/// `minor`: the font follows the theme's body font (`<scheme val="minor"/>`). `dxf`: a
/// differential format's font, which writes only what it states.
fn font_xml(f: &Font, dxf: Option<&DxfStated>, minor: bool) -> String {
    let stated = dxf.cloned().unwrap_or_default();
    let flag = |on: bool, off: bool| if on { Some(true) } else { off.then_some(false) };
    let def = Font::default();
    let color = match f.color {
        Color::Auto if dxf.is_some() => None,
        Color::Auto => Some(craft_xlsx::Color { source: craft_xlsx::ColorSource::Theme(1), tint: 0.0 }),
        Color::Rgb(v) => Some(craft_xlsx::Color { source: craft_xlsx::ColorSource::Rgb(0xFF00_0000 | v), tint: 0.0 }),
        Color::Theme(i, tint) => Some(craft_xlsx::Color { source: craft_xlsx::ColorSource::Theme(u32::from(i)), tint: f64::from(tint) / 1000.0 }),
    };
    let scheme = if dxf.is_none() {
        minor.then_some(craft_xlsx::FontScheme::Minor)
    } else {
        match stated.scheme.as_deref() {
            Some("major") => Some(craft_xlsx::FontScheme::Major),
            Some("minor") => Some(craft_xlsx::FontScheme::Minor),
            Some("none") => Some(craft_xlsx::FontScheme::None),
            _ => None,
        }
    };
    let shared = craft_xlsx::Font {
        bold: flag(f.bold, stated.bold),
        italic: flag(f.italic, stated.italic),
        strike: flag(f.strike, stated.strike),
        outline: flag(f.outline, stated.outline),
        shadow: flag(f.shadow, stated.shadow),
        condense: flag(f.condense, stated.condense),
        extend: flag(f.extend, stated.extend),
        underline: (f.underline != Underline::None || stated.underline).then_some(match f.underline {
            Underline::None => craft_xlsx::Underline::None,
            Underline::Single => craft_xlsx::Underline::Single,
            Underline::Double => craft_xlsx::Underline::Double,
            Underline::SingleAccounting => craft_xlsx::Underline::SingleAccounting,
            Underline::DoubleAccounting => craft_xlsx::Underline::DoubleAccounting,
        }),
        vert_align: match f.vert {
            VertAlign::Baseline => None,
            VertAlign::Superscript => Some(craft_xlsx::Script::Superscript),
            VertAlign::Subscript => Some(craft_xlsx::Script::Subscript),
        },
        size: (dxf.is_none() || stated.size || f.size != def.size).then_some(f64::from(f.size)),
        color,
        name: (dxf.is_none() || stated.name || f.name != def.name).then(|| f.name.clone()),
        family: dxf.is_none().then(|| u32::from(f.family.filter(|v| *v <= MAX_FONT_FAMILY).unwrap_or(DEFAULT_FONT_FAMILY))),
        charset: if dxf.is_none() { f.charset.map(u32::from) } else { None },
        scheme,
    };
    let mut font = shared.to_el("font", false);
    // The model preserves an unrecognized differential scheme as opaque text.
    if dxf.is_some()
        && scheme.is_none()
        && let Some(raw) = &stated.scheme
    {
        font.push(craft_xml::El::new("scheme").with_attr("val", raw));
    }
    let mut s = String::new();
    font.write_xml(&mut s);
    s
}

fn gradient_xml(g: &GradientFill) -> String {
    let attrs = match g.kind {
        GradientKind::Linear { degree } => {
            if degree == 0.0 {
                String::new()
            } else {
                format!(" degree=\"{}\"", num(degree))
            }
        }
        GradientKind::Path { left, right, top, bottom } => {
            format!(" type=\"path\" left=\"{}\" right=\"{}\" top=\"{}\" bottom=\"{}\"", num(left), num(right), num(top), num(bottom))
        }
    };
    let mut s = format!("<fill><gradientFill{attrs}>");
    for stop in &g.stops {
        let _ = write!(s, "<stop position=\"{}\"><color {}/></stop>", num(stop.position), color_attrs(&stop.color));
    }
    s.push_str("</gradientFill></fill>");
    s
}

fn fill_xml(f: &Fill, dxf: bool) -> String {
    if let Some(g) = &f.gradient {
        return gradient_xml(g);
    }
    if f.pattern == PatternType::None {
        return "<fill><patternFill patternType=\"none\"/></fill>".into();
    }
    if dxf && f.pattern == PatternType::Solid {
        let c = color_attrs(&f.fg);
        return format!("<fill><patternFill patternType=\"solid\"><fgColor {c}/><bgColor {c}/></patternFill></fill>");
    }
    let mut s = format!("<fill><patternFill patternType=\"{}\">", pattern_name(f.pattern));
    if f.fg != Color::Auto {
        let _ = write!(s, "<fgColor {}/>", color_attrs(&f.fg));
    } else if f.pattern != PatternType::Gray125 {
        s.push_str("<fgColor indexed=\"64\"/>");
    }
    if f.bg != Color::Auto {
        let _ = write!(s, "<bgColor {}/>", color_attrs(&f.bg));
    } else {
        s.push_str("<bgColor indexed=\"64\"/>");
    }
    s.push_str("</patternFill></fill>");
    s
}

fn line_xml(tag: &str, l: &BorderLine) -> String {
    if l.is_none() {
        return format!("<{tag}/>");
    }
    let color = if l.color == Color::Auto { "<color indexed=\"64\"/>".to_string() } else { format!("<color {}/>", color_attrs(&l.color)) };
    format!("<{tag} style=\"{}\">{color}</{tag}>", border_style_name(l.style))
}

fn border_xml(b: &Borders) -> String {
    let mut s = String::from("<border");
    if !b.diag_up.is_none() {
        s.push_str(" diagonalUp=\"1\"");
    }
    if !b.diag_down.is_none() {
        s.push_str(" diagonalDown=\"1\"");
    }
    s.push('>');
    s.push_str(&line_xml("left", &b.left));
    s.push_str(&line_xml("right", &b.right));
    s.push_str(&line_xml("top", &b.top));
    s.push_str(&line_xml("bottom", &b.bottom));
    let diag = if !b.diag_down.is_none() { b.diag_down } else { b.diag_up };
    s.push_str(&line_xml("diagonal", &diag));
    s.push_str("</border>");
    s
}

fn alignment_xml(a: &Alignment) -> Option<String> {
    // SpreadsheetML has no cell padding: it is not written, and a style that differs from the
    // default only by padding writes no `<alignment>`.
    if (Alignment { padding: [None; 4], ..*a }) == Alignment::default() {
        return None;
    }
    let mut s = String::from("<alignment");
    let h = match a.h {
        HAlign::General => None,
        HAlign::Left => Some("left"),
        HAlign::Center => Some("center"),
        HAlign::Right => Some("right"),
        HAlign::Fill => Some("fill"),
        HAlign::Justify => Some("justify"),
        HAlign::CenterAcross => Some("centerContinuous"),
        HAlign::Distributed => Some("distributed"),
    };
    if let Some(h) = h {
        let _ = write!(s, " horizontal=\"{h}\"");
    }
    let v = match a.v {
        VAlign::Bottom => None,
        VAlign::Top => Some("top"),
        VAlign::Center => Some("center"),
        VAlign::Justify => Some("justify"),
        VAlign::Distributed => Some("distributed"),
    };
    if let Some(v) = v {
        let _ = write!(s, " vertical=\"{v}\"");
    }
    let rot = match a.rotation {
        255 => 255,
        r if (0..=90).contains(&r) => r,
        r if (-90..0).contains(&r) => 90 - r,
        _ => 0,
    };
    if rot != 0 {
        let _ = write!(s, " textRotation=\"{rot}\"");
    }
    if a.wrap {
        s.push_str(" wrapText=\"1\"");
    }
    if a.indent > 0 {
        let _ = write!(s, " indent=\"{}\"", a.indent);
    }
    if a.shrink {
        s.push_str(" shrinkToFit=\"1\"");
    }
    match a.reading_order {
        None => {}
        Some(ReadingOrder::Context) => s.push_str(" readingOrder=\"0\""),
        Some(ReadingOrder::LeftToRight) => s.push_str(" readingOrder=\"1\""),
        Some(ReadingOrder::RightToLeft) => s.push_str(" readingOrder=\"2\""),
    }
    s.push_str("/>");
    Some(s)
}

fn protection_xml(p: &Protection) -> Option<String> {
    if *p == Protection::default() {
        return None;
    }
    Some(format!("<protection locked=\"{}\" hidden=\"{}\"/>", p.locked as u8, p.hidden as u8))
}

/// Interns `items` into a deduplicated list, returning the index.
fn intern<T: Clone + Eq + std::hash::Hash>(list: &mut Vec<T>, map: &mut HashMap<T, u32>, item: &T) -> u32 {
    if let Some(&i) = map.get(item) {
        return i;
    }
    let i = list.len() as u32;
    list.push(item.clone());
    map.insert(item.clone(), i);
    i
}

/// Number format ids assigned while writing. Worksheets that carry inline differential formats
/// (`x14:dxf`) assign ids first, through [`crate::write::Out`]; `styles.xml` lists them all.
#[derive(Default)]
pub struct NumFmts {
    custom: Vec<(u32, String)>,
    map: HashMap<String, u32>,
}

impl NumFmts {
    fn xf_id(&mut self, format: &NumFmt) -> u32 {
        format.xlsx_builtin_id().unwrap_or_else(|| self.id(format.as_str()))
    }

    pub fn id(&mut self, code: &str) -> u32 {
        if let Some(id) = builtin_id(code) {
            return id;
        }
        if let Some(&id) = self.map.get(code) {
            return id;
        }
        let id = 164 + self.custom.len() as u32;
        self.custom.push((id, code.to_string()));
        self.map.insert(code.to_string(), id);
        id
    }
}

/// Style-table entries referenced by the workbook's cells, rows or columns (plus the default
/// style). The table is append-only, so replacing a fill on every cell leaves its former style
/// entry unreferenced; the writer keeps the id valid with an empty `<xf>` instead of interning
/// that entry's (possibly huge) gradient fill, which would keep the save over the node budget.
fn used_styles(wb: &Workbook) -> Vec<bool> {
    let mut used = vec![false; wb.styles.len()];
    let mut mark = |id: gridcraft_model::StyleId| {
        if let Some(slot) = used.get_mut(id.0 as usize) {
            *slot = true;
        }
    };
    mark(gridcraft_model::StyleId::DEFAULT);
    for sheet in &wb.sheets {
        for (_, cell) in sheet.cells.iter() {
            mark(cell.style);
        }
        for line in sheet.rows.values().chain(sheet.cols.values()) {
            if let Some(id) = line.style {
                mark(id);
            }
        }
    }
    used
}

/// `styles.xml` for the workbook: one cell format per model style, in `StyleId` order (so a
/// cell's `s` attribute is its style id), plus the given differential formats.
/// `extra_fmts` are number formats used outside cell styles (PivotTable value fields); `nf`
/// holds the ids worksheets already assigned. The returned map gives the id of every custom
/// format written. Fails when the styles part would hold more XML elements under its root than
/// the reader's whole-part tree budget ([`crate::xml::MAX_XML_NODES`]), which many gradient stops
/// can reach.
pub fn write_styles(wb: &Workbook, dxfs: &[Style], extra_fmts: &[String], mut nf: NumFmts) -> Result<(String, HashMap<String, u32>), IoError> {
    let mut fonts: Vec<Font> = vec![];
    let mut font_map = HashMap::new();
    let mut fills: Vec<Fill> = vec![Fill::default(), Fill { pattern: PatternType::Gray125, fg: Color::Auto, bg: Color::Auto, gradient: None }];
    let mut fill_map: HashMap<Fill, u32> = fills.iter().enumerate().map(|(i, f)| (f.clone(), i as u32)).collect();
    let mut borders: Vec<Borders> = vec![Borders::default()];
    let mut border_map: HashMap<Borders, u32> = HashMap::from([(Borders::default(), 0)]);
    // The default style's font is font 0.
    intern(&mut fonts, &mut font_map, &wb.styles.get(gridcraft_model::StyleId::DEFAULT).font);

    let used = used_styles(wb);
    let mut xfs = String::new();
    let mut count = 0;
    for (id, st) in wb.styles.iter() {
        if !used.get(id.0 as usize).copied().unwrap_or(true) {
            // Keep a placeholder so later style ids stay valid, without interning a fill, border
            // or number format nothing uses. The font still comes from every XF: a shared string's
            // `phoneticPr fontId` can point at a font that only an otherwise unused XF holds.
            let font = intern(&mut fonts, &mut font_map, &st.font);
            let _ = write!(xfs, "<xf numFmtId=\"0\" fontId=\"{font}\" fillId=\"0\" borderId=\"0\"/>");
            count += 1;
            continue;
        }
        let font = intern(&mut fonts, &mut font_map, &st.font);
        let fill = intern(&mut fills, &mut fill_map, &st.fill);
        let border = intern(&mut borders, &mut border_map, &st.borders);
        // A checkbox is General plus the feature-property-bag complement (see `feature_bags`).
        let checkbox = st.num_fmt.as_str() == "checkbox";
        let fmt = if checkbox { 0 } else { nf.xf_id(&st.num_fmt) };
        let _ = write!(xfs, "<xf numFmtId=\"{fmt}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"{border}\" xfId=\"0\"");
        if fmt != 0 {
            xfs.push_str(" applyNumberFormat=\"1\"");
        }
        if font != 0 {
            xfs.push_str(" applyFont=\"1\"");
        }
        if fill != 0 {
            xfs.push_str(" applyFill=\"1\"");
        }
        if border != 0 {
            xfs.push_str(" applyBorder=\"1\"");
        }
        let al = alignment_xml(&st.align);
        let pr = protection_xml(&st.protection);
        if al.is_some() {
            xfs.push_str(" applyAlignment=\"1\"");
        }
        if pr.is_some() {
            xfs.push_str(" applyProtection=\"1\"");
        }
        if al.is_none() && pr.is_none() && !checkbox {
            xfs.push_str("/>");
        } else {
            xfs.push('>');
            xfs.push_str(&al.unwrap_or_default());
            xfs.push_str(&pr.unwrap_or_default());
            if checkbox {
                xfs.push_str(&crate::feature_bags::checkbox_xf_ext());
            }
            xfs.push_str("</xf>");
        }
        count += 1;
    }

    // Named cell styles.
    let mut style_xfs = String::from("<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/>");
    let mut cell_styles = String::from("<cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/>");
    let mut named = 1;
    for (name, st) in &wb.cell_styles {
        if name.is_empty() || name == "Normal" {
            continue;
        }
        let font = intern(&mut fonts, &mut font_map, &st.font);
        let fill = intern(&mut fills, &mut fill_map, &st.fill);
        let border = intern(&mut borders, &mut border_map, &st.borders);
        let fmt = nf.xf_id(&st.num_fmt);
        let _ = write!(style_xfs, "<xf numFmtId=\"{fmt}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"{border}\"");
        let al = alignment_xml(&st.align);
        let pr = protection_xml(&st.protection);
        if al.is_none() && pr.is_none() {
            style_xfs.push_str("/>");
        } else {
            let _ = write!(style_xfs, ">{}{}</xf>", al.unwrap_or_default(), pr.unwrap_or_default());
        }
        let _ = write!(cell_styles, "<cellStyle name=\"{}\" xfId=\"{named}\" customBuiltin=\"1\"/>", esc_attr(name));
        named += 1;
    }

    let mut dx = String::new();
    for d in dxfs {
        dx.push_str(&dxf_xml("dxf", d, &mut nf));
    }
    for f in extra_fmts {
        nf.id(f);
    }
    let table_styles = wb.preserved_table_styles.as_deref();
    if let Some(styles) = table_styles {
        crate::table_styles::write_dxfs(styles, &mut dx, &mut nf);
    }

    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
    );
    if !nf.custom.is_empty() {
        let _ = write!(s, "<numFmts count=\"{}\">", nf.custom.len());
        for (id, code) in &nf.custom {
            let _ = write!(s, "<numFmt numFmtId=\"{id}\" formatCode=\"{}\"/>", esc_attr(code));
        }
        s.push_str("</numFmts>");
    }
    let _ = write!(s, "<fonts count=\"{}\">", fonts.len());
    for (i, f) in fonts.iter().enumerate() {
        // A Normal font in the theme's body face follows the theme, as Excel writes it (#805); so
        // does every other body-face font that kept the scheme link (#2517).
        s.push_str(&font_xml(f, None, (i == 0 || f.minor) && f.name == wb.theme.minor_font));
    }
    let _ = write!(s, "</fonts><fills count=\"{}\">", fills.len());
    for f in &fills {
        s.push_str(&fill_xml(f, false));
    }
    let _ = write!(s, "</fills><borders count=\"{}\">", borders.len());
    for b in &borders {
        s.push_str(&border_xml(b));
    }
    let _ = write!(s, "</borders><cellStyleXfs count=\"{named}\">{style_xfs}</cellStyleXfs>");
    let _ = write!(s, "<cellXfs count=\"{count}\">{xfs}</cellXfs>");
    let _ = write!(s, "<cellStyles count=\"{named}\">{cell_styles}</cellStyles>");
    let dxf_count = dxfs.len() + table_styles.map_or(0, |styles| styles.dxfs.len());
    let _ = write!(s, "<dxfs count=\"{dxf_count}\"");
    if let Some(styles) = table_styles {
        for (prefix, uri) in &styles.dxf_namespaces {
            if craft_xml::is_name(prefix) && !prefix.contains(':') {
                let _ = write!(s, " xmlns:{prefix}=\"{}\"", esc_attr(uri));
            }
        }
    }
    let _ = write!(s, ">{dx}</dxfs>");
    if let Some(styles) = table_styles {
        crate::table_styles::write(styles, dxfs.len(), &mut s);
    } else {
        s.push_str("<tableStyles count=\"0\" defaultTableStyle=\"TableStyleMedium2\" defaultPivotStyle=\"PivotStyleLight16\"/>");
    }
    s.push_str("</styleSheet>");
    // The root `<styleSheet>` is not one of the elements the reader counts in its tree budget.
    if crate::xml::element_count(&s).saturating_sub(1) > crate::xml::MAX_XML_NODES {
        return Err(IoError::TooLarge(format!(
            "xl/styles.xml would hold more than {} XML elements; reduce the number of gradient stops or styles before saving",
            crate::xml::MAX_XML_NODES
        )));
    }
    Ok((s, nf.map))
}

/// A differential format element named `tag` (`dxf`, or `x14:dxf` inline in a worksheet rule).
pub fn dxf_xml(tag: &str, d: &Style, nf: &mut NumFmts) -> String {
    let mut dx = format!("<{tag}>");
    let def = Style::default();
    if d.font.bold
        || d.font.italic
        || d.font.strike
        || d.font.outline
        || d.font.shadow
        || d.font.condense
        || d.font.extend
        || d.font.underline != Underline::None
        || d.font.color != Color::Auto
        || d.font.vert != VertAlign::Baseline
        || d.font.size != def.font.size
        || d.font.name != def.font.name
        || d.dxf_stated.bold
        || d.dxf_stated.italic
        || d.dxf_stated.strike
        || d.dxf_stated.outline
        || d.dxf_stated.shadow
        || d.dxf_stated.condense
        || d.dxf_stated.extend
        || d.dxf_stated.underline
        || d.dxf_stated.size
        || d.dxf_stated.name
        || d.dxf_stated.scheme.is_some()
    {
        dx.push_str(&font_xml(&d.font, Some(&d.dxf_stated), false));
    }
    if d.num_fmt.as_str() != def.num_fmt.as_str() {
        let id = nf.id(d.num_fmt.as_str());
        let _ = write!(dx, "<numFmt numFmtId=\"{id}\" formatCode=\"{}\"/>", esc_attr(d.num_fmt.as_str()));
    }
    if d.fill != def.fill {
        dx.push_str(&fill_xml(&d.fill, true));
    }
    if let Some(a) = alignment_xml(&d.align) {
        dx.push_str(&a);
    }
    if d.borders != def.borders {
        dx.push_str(&border_xml(&d.borders));
    }
    if d.dxf_stated.protection || d.protection != def.protection {
        let _ = write!(dx, "<protection locked=\"{}\" hidden=\"{}\"/>", d.protection.locked as u8, d.protection.hidden as u8);
    }
    let _ = write!(dx, "</{tag}>");
    dx
}

/// Index of a differential format, adding it when new.
pub fn dxf_id(dxfs: &mut Vec<Style>, s: &Style) -> u32 {
    if let Some(i) = dxfs.iter().position(|d| d == s) {
        return i as u32;
    }
    dxfs.push(s.clone());
    (dxfs.len() - 1) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_or_invalid_reading_order_is_unspecified() {
        for attribute in ["", " readingOrder=\"3\"", " readingOrder=\"-1\"", " readingOrder=\"rtl\"", " readingOrder=\"4294967296\""] {
            let xml = format!("<alignment{attribute}/>");
            let align = read_alignment(&crate::xml::parse(xml.as_bytes()).unwrap());
            assert_eq!(align, Alignment::default(), "{attribute}");
            assert_eq!(alignment_xml(&align), None);
        }
    }

    #[test]
    fn reading_order_survives_cell_named_and_differential_style_roundtrips() {
        for order in [0, 1, 2] {
            let xml = format!(
                r#"<styleSheet><cellXfs><xf/><xf><alignment readingOrder="{order}"/></xf></cellXfs>
                <cellStyleXfs><xf><alignment readingOrder="{order}"/></xf></cellStyleXfs>
                <cellStyles><cellStyle name="Directional" xfId="0"/></cellStyles>
                <dxfs><dxf><alignment readingOrder="{order}"/></dxf></dxfs></styleSheet>"#
            );
            let styles = read_styles(&crate::xml::parse(xml.as_bytes()).unwrap(), &[], "Calibri");
            let mut wb = Workbook::new();
            let id = wb.styles.intern(styles.xfs[1].clone());
            wb.sheet_mut(0).unwrap().set_style(gridcraft_core::CellRef::new(0, 0), id);
            wb.cell_styles = styles.named.clone();
            let (xml, _) = write_styles(&wb, &styles.dxfs, &[], NumFmts::default()).unwrap();
            let root = crate::xml::parse(xml.as_bytes()).unwrap();
            for section in ["dxfs", "cellXfs", "cellStyleXfs"] {
                let orders: Vec<_> = root
                    .child(section)
                    .unwrap()
                    .children
                    .iter()
                    .filter_map(|style| style.child("alignment").and_then(|a| a.attr_u32("readingOrder")))
                    .collect();
                assert_eq!(orders, [order], "{section}");
            }
            let reopened = read_styles(&root, &[], "Calibri");
            assert_eq!(reopened.xfs[1].align, styles.xfs[1].align);
            assert_eq!(reopened.named, styles.named);
            assert_eq!(reopened.dxfs, styles.dxfs);
        }
    }

    #[test]
    fn gradient_without_stops_keeps_its_geometry() {
        let xml = r#"<styleSheet><fills><fill><patternFill patternType="none"/></fill>
            <fill><gradientFill degree="45"/></fill></fills>
            <cellXfs><xf/><xf fillId="1"/></cellXfs></styleSheet>"#;
        let styles = read_styles(&crate::xml::parse(xml.as_bytes()).unwrap(), &[], "Calibri");
        let g = styles.xfs[1].fill.gradient.as_ref().expect("an empty gradient is still a gradient");
        assert!(g.stops.is_empty());
        assert!(matches!(g.kind, GradientKind::Linear { degree } if degree == 45.0));
        let mut wb = Workbook::new();
        let id = wb.styles.intern(styles.xfs[1].clone());
        wb.sheet_mut(0).unwrap().set_style(gridcraft_core::CellRef::new(0, 0), id);
        let (xml, _) = write_styles(&wb, &[], &[], NumFmts::default()).unwrap();
        assert!(xml.contains("<gradientFill degree=\"45\">"), "the degree must be written: {xml}");
        let reopened = read_styles(&crate::xml::parse(xml.as_bytes()).unwrap(), &[], "Calibri");
        let again = reopened.xfs[1].fill.gradient.as_ref().expect("an empty gradient survives a round trip");
        assert!(again.stops.is_empty());
        assert!(matches!(again.kind, GradientKind::Linear { degree } if degree == 45.0));
    }

    #[test]
    fn formats_sharing_a_fill_share_its_gradient_stops() {
        let xml = r#"<styleSheet><fills><fill><patternFill patternType="none"/></fill><fill><gradientFill degree="90">
            <stop position="0"><color rgb="FFFF0000"/></stop><stop position="1"><color rgb="FF0000FF"/></stop>
            </gradientFill></fill></fills>
            <cellXfs><xf fillId="1"/><xf fillId="1"><alignment horizontal="center"/></xf></cellXfs></styleSheet>"#;
        let styles = read_styles(&crate::xml::parse(xml.as_bytes()).unwrap(), &[], "Calibri");
        let a = styles.xfs[0].fill.gradient.as_ref().unwrap();
        let b = styles.xfs[1].fill.gradient.as_ref().unwrap();
        assert!(a.ptr_eq(b), "one file fill must not be copied once per cell format");
    }

    #[test]
    fn a_gradient_with_many_stops_round_trips_every_stop() {
        // More stops than the renderers sample: the styles part keeps every one, or saving an
        // imported file silently changes its gradient.
        let total = 1025usize;
        let stops: Vec<GradientStop> = (0..total)
            .map(|i| GradientStop {
                position: i as f64 / (total - 1) as f64,
                color: Color::Rgb(if i == total / 2 { 0x00FF00 } else { 0x010000 + i as u32 }),
            })
            .collect();
        let mut wb = Workbook::new();
        let id = wb.styles.intern(Style { fill: Fill::gradient(GradientKind::Linear { degree: 90.0 }, stops), ..Style::default() });
        wb.sheet_mut(0).unwrap().set_style(gridcraft_core::CellRef::new(0, 0), id);
        let (xml, _) = write_styles(&wb, &[], &[], NumFmts::default()).expect("within the node budget");
        let root = crate::xml::parse(xml.as_bytes()).expect("the styles part reopens");
        let reopened = read_styles(&root, &[], "Calibri");
        let g = reopened.xfs.get(id.0 as usize).and_then(|s| s.fill.gradient.as_ref()).expect("gradient survives the round trip");
        assert_eq!(g.stops.len(), total, "every stop is written and read back");
        let middle = g.stops.iter().find(|s| (s.position - 0.5).abs() < 1e-12).expect("the stop at 0.5 survives");
        assert_eq!(middle.color, Color::Rgb(0x00FF00));
    }

    #[test]
    fn a_styles_part_over_the_node_budget_is_refused() {
        // Each stop writes two elements; one gradient with more stops than the reader's whole-part
        // tree budget must fail to save rather than write a file this build cannot reopen.
        let total = crate::xml::MAX_XML_NODES / 2 + 32;
        let stops: Vec<GradientStop> =
            (0..total).map(|i| GradientStop { position: i as f64 / (total - 1) as f64, color: Color::Rgb(i as u32) }).collect();
        let mut wb = Workbook::new();
        let id = wb.styles.intern(Style { fill: Fill::gradient(GradientKind::Linear { degree: 0.0 }, stops), ..Style::default() });
        wb.sheet_mut(0).unwrap().set_style(gridcraft_core::CellRef::new(0, 0), id);
        let err = write_styles(&wb, &[], &[], NumFmts::default()).expect_err("over the node budget");
        assert!(matches!(&err, IoError::TooLarge(m) if m.contains("styles.xml")), "unexpected error: {err}");
    }

    #[test]
    fn an_unused_styles_font_is_written_for_phonetic_references() {
        // A used shared string can carry `phoneticPr fontId="1"` while the only XF holding font 1
        // is otherwise unused; dropping that font would leave a dangling reference.
        let mut wb = Workbook::new();
        let mut st = Style::default();
        st.font.name = "Phonetic Face".into();
        let unused = wb.styles.intern(st);
        assert!(!used_styles(&wb).get(unused.0 as usize).copied().unwrap_or(false));
        let (xml, _) = write_styles(&wb, &[], &[], NumFmts::default()).unwrap();
        assert!(xml.contains("Phonetic Face"), "the unused XF's font survives: {xml}");
    }

    #[test]
    fn an_unused_style_over_the_budget_does_not_block_saving() {
        // Replacing a huge imported fill on every cell leaves the old style entry in the
        // append-only table. The writer must not serialise that unreferenced entry's fill.
        let total = crate::xml::MAX_XML_NODES / 2 + 32;
        let stops: Vec<GradientStop> =
            (0..total).map(|i| GradientStop { position: i as f64 / (total - 1) as f64, color: Color::Rgb(i as u32) }).collect();
        let mut wb = Workbook::new();
        let huge = wb.styles.intern(Style { fill: Fill::gradient(GradientKind::Linear { degree: 0.0 }, stops), ..Style::default() });
        let solid = wb.styles.intern(Style { fill: Fill::solid(Color::Rgb(0x00FF00)), ..Style::default() });
        assert_ne!(huge, solid);
        wb.sheet_mut(0).unwrap().set_style(gridcraft_core::CellRef::new(0, 0), solid);
        let (xml, _) = write_styles(&wb, &[], &[], NumFmts::default()).expect("the unused style's fill is not written");
        assert!(!xml.contains("<gradientFill"), "the unreferenced fill is omitted: {xml}");
        let root = crate::xml::parse(xml.as_bytes()).unwrap();
        let reopened = read_styles(&root, &[], "Calibri");
        assert_eq!(reopened.xfs.len(), 3, "the style ids stay valid");
        assert_eq!(reopened.xfs[solid.0 as usize].fill, Fill::solid(Color::Rgb(0x00FF00)));
        assert_eq!(reopened.xfs[huge.0 as usize].fill, Fill::default());
    }

    #[test]
    fn a_large_styles_part_within_the_reader_budget_saves() {
        // 400,000 stops write about 800,000 elements (plus closing tags, which the reader does
        // not count): within the reader's 1,000,000-element tree budget, so the save succeeds.
        let total = 400_000usize;
        let stops: Vec<GradientStop> =
            (0..total).map(|i| GradientStop { position: i as f64 / (total - 1) as f64, color: Color::Rgb(i as u32) }).collect();
        let mut wb = Workbook::new();
        let id = wb.styles.intern(Style { fill: Fill::gradient(GradientKind::Linear { degree: 0.0 }, stops), ..Style::default() });
        wb.sheet_mut(0).unwrap().set_style(gridcraft_core::CellRef::new(0, 0), id);
        let (xml, _) = write_styles(&wb, &[], &[], NumFmts::default()).expect("within the reader's node budget");
        assert_eq!(xml.matches("<stop ").count(), total, "every stop is written");
        assert!(crate::xml::element_count(&xml).saturating_sub(1) <= crate::xml::MAX_XML_NODES);
    }
}
