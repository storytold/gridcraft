//! `styles.xml`: reading cell formats and differential formats into model styles, and writing
//! the workbook's style table.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use gridcraft_model::style::{DxfStated, Protection};
use gridcraft_model::{
    Alignment, BorderLine, BorderStyle, Borders, Color, Fill, Font, HAlign, NumFmt, PatternType, ReadingOrder, Style, Underline, VAlign, VertAlign,
    Workbook,
};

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
    /// The fonts in file order, as the cell formats see them.
    pub fonts: Vec<Font>,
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

/// Bound the name copied into cell formats, not the name stored in the theme itself.
pub fn cell_font_name(name: &str) -> &str {
    name.char_indices().nth(MAX_FONT_NAME_CHARS).map_or(name, |(end, _)| &name[..end])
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
        name: f.name.as_deref().map(|n| cell_font_name(n).to_owned()).unwrap_or(def.name),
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
        shortened_minor: false,
        // Text 1 (dk1) is what automatic font colour means in practice.
        color: if color == Color::Theme(1, 0) { Color::Auto } else { color },
    }
}

/// The font of the Normal style: the built-in style 0, whatever its name (ECMA-376 Part 1, 18.8.7).
/// In a file without that style, cell format 0 is Normal.
fn normal_font(root: &El) -> Option<&El> {
    let xf = |list: &str, id: u32| root.child(list).and_then(|x| x.kids("xf").nth(id as usize));
    let style = root.child("cellStyles").and_then(|s| s.kids("cellStyle").find(|s| s.attr_u32("builtinId") == Some(0)));
    let normal = style.and_then(|s| xf("cellStyleXfs", s.attr_u32("xfId")?)).or_else(|| xf("cellXfs", 0));
    let id = normal.and_then(|xf| xf.attr_u32("fontId")).unwrap_or(0);
    root.child("fonts")?.kids("font").nth(id as usize)
}

/// A cell font. Its size and its name are optional and have no default in the format (ECMA-376
/// Part 1, 18.8.22 and A.2), and Normal applies by default (18.8.7): what the font leaves out of
/// them is as in `normal`. Normal itself has no parent but can still follow the theme's body font.
pub fn read_cell_font(e: &El, palette: &[u32], normal: Option<&Font>, minor_font: &str) -> Font {
    let stated = craft_xlsx::Font::read(&crate::chart::to_craft_el(e));
    let mut f = model_font(&stated, palette);
    let body_name = cell_font_name(minor_font);
    if stated.size.is_none()
        && let Some(normal) = normal
    {
        f.size = normal.size;
    }
    if stated.name.is_none() {
        if f.minor {
            // It states only that it follows the theme's body font.
            f.name = body_name.to_owned();
        } else if let Some(normal) = normal {
            f.name.clone_from(&normal.name);
            // Check presence before conversion: the model has no value for a stated family 2, nor for
            // a stated scheme other than the body font's.
            if stated.family.is_none() {
                f.family = normal.family;
            }
            if stated.charset.is_none() {
                f.charset = normal.charset;
            }
            if stated.scheme.is_none() {
                f.minor = normal.minor;
                f.shortened_minor = normal.shortened_minor;
                return f;
            }
        }
    }
    if f.name == body_name {
        // The shared reader already limits the name. The XML must name the full face or
        // the shortened spelling that we save, not a different face with the same prefix.
        f.minor &= e.child_val("name").is_none_or(|name| name == body_name || name == minor_font);
        f.shortened_minor = f.minor && body_name.len() < minor_font.len();
    } else {
        // Other faces normally have the flag of a new font, unless the file opted out.
        f.minor = stated.scheme != Some(craft_xlsx::FontScheme::None);
    }
    f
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
        return Fill { pattern, fg, bg };
    }
    if let Some(g) = e.child("gradientFill") {
        // Approximated by the first stop's colour.
        if let Some(c) = g.kids("stop").next().and_then(|s| s.child("color")) {
            return Fill::solid(read_color(c, palette));
        }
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
        s.fill = *f;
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
    let normal = normal_font(root).map_or_else(Font::default, |e| read_cell_font(e, &palette, None, minor_font));
    let body_font = |e: &El| read_cell_font(e, &palette, Some(&normal), minor_font);
    let mut fonts: Vec<Font> = root.child("fonts").map(|f| f.kids("font").map(body_font).collect()).unwrap_or_default();
    // The default follows the full body name (#805). Set its link before interning styles:
    // a second font that explicitly opts out can otherwise become identical to the default.
    let default_id = root.path(&["cellXfs", "xf"]).and_then(|xf| xf.attr_u32("fontId")).unwrap_or(0);
    if let Some(default) = fonts.get_mut(default_id as usize) {
        default.minor |= default.name == minor_font;
    }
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
    StylesIn { xfs, fonts, dxfs, palette, named, num_fmts: fmts }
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

/// A differential format's font writes only what it states, including its own scheme.
fn font_xml(f: &Font, dxf: Option<&DxfStated>, cell_scheme: Option<craft_xlsx::FontScheme>) -> String {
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
        cell_scheme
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

fn fill_xml(f: &Fill, dxf: bool) -> String {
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

/// `styles.xml` for the workbook: one cell format per model style, in `StyleId` order (so a
/// cell's `s` attribute is its style id), plus the given differential formats.
/// `extra_fmts` are number formats used outside cell styles (PivotTable value fields); `nf`
/// holds the ids worksheets already assigned. The returned map gives the id of every custom
/// format written, and the second the id of every font written, for a reference outside the
/// cell formats (the phonetic runs' `fontId`).
pub fn write_styles(wb: &Workbook, dxfs: &[Style], extra_fmts: &[String], mut nf: NumFmts) -> (String, HashMap<String, u32>, HashMap<Font, u32>) {
    let mut fonts: Vec<Font> = vec![];
    let mut font_map = HashMap::new();
    let mut fills: Vec<Fill> = vec![Fill::default(), Fill { pattern: PatternType::Gray125, fg: Color::Auto, bg: Color::Auto }];
    let mut fill_map: HashMap<Fill, u32> = fills.iter().enumerate().map(|(i, f)| (*f, i as u32)).collect();
    let mut borders: Vec<Borders> = vec![Borders::default()];
    let mut border_map: HashMap<Borders, u32> = HashMap::from([(Borders::default(), 0)]);
    // The theme may have changed since import. Give the default its link before interning
    // fonts too, so that its font 0 cannot carry the link to an unlinked cell or named style.
    let mut default = wb.styles.get(gridcraft_model::StyleId::DEFAULT).font.clone();
    default.minor |= default.name == wb.theme.minor_font;

    let mut xfs = String::new();
    let mut count = 0;
    for (id, st) in wb.styles.iter() {
        let face = if id == gridcraft_model::StyleId::DEFAULT { &default } else { &st.font };
        let font = intern(&mut fonts, &mut font_map, face);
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
    // A phonetic run's font can be one that no cell format uses: it belongs to the table too,
    // so the saved `fontId` finds it.
    for p in &wb.phonetics {
        if let Some(font) = p.props.as_ref().and_then(|pr| pr.font.as_ref()) {
            intern(&mut fonts, &mut font_map, font);
        }
    }
    let imported_name = cell_font_name(&wb.theme.minor_font);
    let _ = write!(s, "<fonts count=\"{}\">", fonts.len());
    for (i, f) in fonts.iter().enumerate() {
        // A Normal font in the theme's body face follows the theme, as Excel writes it (#805); so
        // does every other body-face font that kept the scheme link (#2517).
        let follows = (i == 0 || f.minor) && f.name == wb.theme.minor_font;
        let shortened = f.minor && f.shortened_minor && f.name == imported_name;
        let scheme = if follows || shortened {
            Some(craft_xlsx::FontScheme::Minor)
        } else {
            // Outside the body face an omitted scheme would restore the flag on reopen.
            (!f.minor && f.name != imported_name).then_some(craft_xlsx::FontScheme::None)
        };
        s.push_str(&font_xml(f, None, scheme));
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
    (s, nf.map, font_map)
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
        dx.push_str(&font_xml(&d.font, Some(&d.dxf_stated), None));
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
    fn normal_without_a_name_or_scheme_keeps_the_default_face() {
        let xml = br#"<styleSheet><fonts><font/><font><b/></font></fonts><cellXfs><xf fontId="0"/><xf fontId="1"/></cellXfs></styleSheet>"#;
        let styles = read_styles(&crate::xml::parse(xml).unwrap(), &[], "Arial");
        let faces: Vec<_> = styles.xfs.iter().map(|s| (s.font.name.as_str(), s.font.size)).collect();
        assert_eq!(faces, [(gridcraft_model::DEFAULT_FONT, gridcraft_model::DEFAULT_FONT_SIZE); 2]);
    }

    /// Cell formats 1 to 4 omit the size, the name, both with a minor scheme, and both with a stated
    /// family and character set. Font 0, that of cell format 0 (font 1) and that of the
    /// second style format (font 2) differ; `cell_styles` names the style formats.
    fn read_partial_fonts(cell_styles: &str) -> StylesIn {
        let xml = format!(
            r#"<styleSheet><fonts><font><sz val="20"/><name val="Georgia"/></font>
            <font><sz val="16"/><name val="Calibri"/><scheme val="minor"/></font>
            <font><sz val="10"/><name val="Cambria"/><family val="1"/><charset val="204"/></font>
            <font><b/><name val="Arial"/></font><font><i/><sz val="14"/></font><font><strike/><scheme val="minor"/></font>
            <font><family val="2"/><charset val="128"/></font></fonts>
            <cellStyleXfs><xf fontId="0"/><xf fontId="2"/></cellStyleXfs>
            <cellXfs><xf fontId="1"/><xf fontId="3"/><xf fontId="4"/><xf fontId="5"/><xf fontId="6"/></cellXfs>{cell_styles}</styleSheet>"#
        );
        read_styles(&crate::xml::parse(xml.as_bytes()).unwrap(), &[], "Calibri")
    }

    /// Normal is the built-in style 0, whatever it is called and wherever it stands.
    const NORMAL_LISTED_LAST: &str =
        r#"<cellStyles><cellStyle name="Title" xfId="0" builtinId="15"/><cellStyle name="Standard" xfId="1" builtinId="0"/></cellStyles>"#;

    #[test]
    fn a_cell_font_takes_the_size_and_name_it_leaves_out_from_the_normal_style() {
        // A file that lists no Normal style has cell format 0 for it.
        for (cell_styles, name, size) in [(NORMAL_LISTED_LAST, "Cambria", 10.0), ("", "Calibri", 16.0)] {
            let styles = read_partial_fonts(cell_styles);
            let fonts: Vec<_> = styles.xfs[1..].iter().map(|s| (s.font.name.as_str(), s.font.size)).collect();
            assert_eq!(fonts, [("Arial", size), (name, 14.0), ("Calibri", size), (name, size)], "{cell_styles}");
            let explicit = &styles.xfs[4].font;
            assert_eq!((explicit.family, explicit.charset), (None, Some(128)), "family 2 is the default; {cell_styles}");
        }
    }

    #[test]
    fn a_save_states_the_size_and_face_that_a_cell_font_left_out() {
        // Of each saved font: size, name, family, character set and scheme.
        for (cell_styles, expected) in [
            (NORMAL_LISTED_LAST, ["10 Arial 2 - -", "14 Cambria 1 204 -", "10 Calibri 2 - minor", "10 Cambria 2 128 -"]),
            ("", ["16 Arial 2 - -", "14 Calibri 2 - minor", "16 Calibri 2 - minor", "16 Calibri 2 128 minor"]),
        ] {
            let read = read_partial_fonts(cell_styles);
            let mut wb = Workbook::new();
            wb.styles = gridcraft_model::StyleTable::with_default(read.xfs[0].clone());
            for style in &read.xfs[1..] {
                wb.styles.intern(style.clone());
            }
            let (xml, _, _) = write_styles(&wb, &[], &[], NumFmts::default());
            let root = crate::xml::parse(xml.as_bytes()).unwrap();
            let parts = |f: &El| ["sz", "name", "family", "charset", "scheme"].map(|c| f.child_val(c).unwrap_or("-").to_string()).join(" ");
            let saved: Vec<_> = root.child("fonts").unwrap().kids("font").skip(1).map(parts).collect();
            assert_eq!(saved, expected, "{cell_styles}");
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
            wb.styles.intern(styles.xfs[1].clone());
            wb.cell_styles = styles.named.clone();
            let (xml, _, _) = write_styles(&wb, &styles.dxfs, &[], NumFmts::default());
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
}
