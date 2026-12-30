//! Cell styles (font, fill, borders, alignment, number format, protection), interned per
//! workbook.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct StyleId(pub u32);

impl StyleId {
    pub const DEFAULT: StyleId = StyleId(0);
}

/// A colour: explicit RGB, a theme slot with tint, or automatic (black text / no fill).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Color {
    #[default]
    Auto,
    /// 0xRRGGBB
    Rgb(u32),
    /// Theme index (0 = Background 1 / lt1, 1 = Text 1 / dk1, 2 = lt2, 3 = dk2, 4–9 = Accent 1–6,
    /// 10 hyperlink, 11 followed) and tint in thousandths (-1000..=1000).
    Theme(u8, i16),
}

impl Color {
    pub fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color::Rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32)
    }
    pub fn from_hex(s: &str) -> Option<Color> {
        let h = s.trim().trim_start_matches('#');
        let h = if h.len() == 8 { h.get(2..)? } else { h };
        if h.len() != 6 {
            return None;
        }
        u32::from_str_radix(h, 16).ok().map(Color::Rgb)
    }
    /// Resolved RGB, `None` for automatic.
    pub fn resolve(&self, theme: &Theme) -> Option<[u8; 3]> {
        match *self {
            Color::Auto => None,
            Color::Rgb(v) => Some([(v >> 16) as u8, (v >> 8) as u8, v as u8]),
            Color::Theme(i, tint) => {
                let base = theme.colors.get(i as usize).copied().unwrap_or(0);
                Some(apply_tint([(base >> 16) as u8, (base >> 8) as u8, base as u8], tint as f64 / 1000.0))
            }
        }
    }
    pub fn hex(&self, theme: &Theme) -> Option<String> {
        self.resolve(theme).map(|[r, g, b]| format!("#{r:02X}{g:02X}{b:02X}"))
    }
}

/// Tint as in ECMA-376: lighten towards white (positive) or darken (negative) in HSL luminance.
pub fn apply_tint(rgb: [u8; 3], tint: f64) -> [u8; 3] {
    if tint == 0.0 {
        return rgb;
    }
    let (h, s, l) = rgb_to_hsl(rgb);
    let l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint };
    hsl_to_rgb(h, s, l.clamp(0.0, 1.0))
}

fn rgb_to_hsl([r, g, b]: [u8; 3]) -> (f64, f64, f64) {
    let (r, g, b) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> [u8; 3] {
    if s == 0.0 {
        let v = (l * 255.0).round() as u8;
        return [v, v, v];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [(hue(h + 1.0 / 3.0) * 255.0).round() as u8, (hue(h) * 255.0).round() as u8, (hue(h - 1.0 / 3.0) * 255.0).round() as u8]
}

/// Workbook theme: 12 colours and the heading/body fonts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    pub name: String,
    /// lt1, dk1, lt2, dk2, accent1..6, hlink, folHlink (0xRRGGBB).
    pub colors: [u32; 12],
    pub major_font: String,
    pub minor_font: String,
    /// The heading font's East Asian typeface (`<a:ea>`); empty when the file did not set one.
    #[serde(default)]
    pub major_font_ea: String,
    /// The body font's East Asian typeface (`<a:ea>`); empty when the file did not set one.
    #[serde(default)]
    pub minor_font_ea: String,
    /// The heading font's complex-script typeface (`<a:cs>`); empty when the file did not set one.
    #[serde(default)]
    pub major_font_cs: String,
    /// The body font's complex-script typeface (`<a:cs>`); empty when the file did not set one.
    #[serde(default)]
    pub minor_font_cs: String,
    /// The heading font's per-script typefaces (`<a:font script="Arab" typeface="…"/>`), as
    /// (script, typeface) in file order.
    #[serde(default)]
    pub major_font_scripts: Vec<(String, String)>,
    /// The body font's per-script typefaces, as (script, typeface) in file order.
    #[serde(default)]
    pub minor_font_scripts: Vec<(String, String)>,
}

impl Default for Theme {
    /// GridCraft's own default theme ("Craft"): original palette. The East Asian and
    /// complex-script typefaces stay empty: the file did not set one.
    fn default() -> Self {
        Theme {
            name: "Craft".into(),
            colors: [0xFFFFFF, 0x000000, 0xE8E8E8, 0x0E2841, 0x156082, 0xE97132, 0x196B24, 0x0F9ED5, 0xA02B93, 0x4EA72E, 0x467886, 0x96607D],
            major_font: crate::DEFAULT_FONT.into(),
            minor_font: crate::DEFAULT_FONT.into(),
            major_font_ea: String::new(),
            minor_font_ea: String::new(),
            major_font_cs: String::new(),
            minor_font_cs: String::new(),
            major_font_scripts: Vec::new(),
            minor_font_scripts: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    SingleAccounting,
    DoubleAccounting,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VertAlign {
    #[default]
    Baseline,
    Superscript,
    Subscript,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Font {
    pub name: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: Underline,
    pub strike: bool,
    pub color: Color,
    pub vert: VertAlign,
    /// Windows character set the font was chosen for (178 = Arabic); kept so Excel substitutes a font for the same script.
    #[serde(default)]
    pub charset: Option<u8>,
    /// Font family class (1 roman, 2 swiss, 3 modern…); `None` is swiss, the default.
    #[serde(default)]
    pub family: Option<u8>,
    /// The font follows the theme's body font (`<scheme val="minor"/>`) while its face is the
    /// theme's minor font. Fonts derived from it (bold, a colour, a size) keep the link.
    #[serde(default = "default_minor")]
    pub minor: bool,
    /// Outlined (hollow) letters: an XLSX `<outline/>`. Kept and saved; GridCraft does not
    /// draw it yet (the letters render solid). Always serialized, so a whole style sent back
    /// through `home.formatCells` (the Format Cells dialog) clears it.
    #[serde(default)]
    pub outline: bool,
    /// XLSX font effects (this one, `condense` and `extend`) kept through open and save;
    /// rendering is not implemented yet. Unlike `outline`, plain serde leaves them out when off,
    /// and `home.formatCells` leaves an omitted key unchanged: a caller that sends a whole style
    /// to clear them must serialize it with the engine's `format_cells_style_json`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shadow: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub condense: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub extend: bool,
}

fn default_minor() -> bool {
    true
}

impl Eq for Font {}
impl Hash for Font {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.name.hash(h);
        self.size.to_bits().hash(h);
        (self.bold, self.italic, self.underline, self.strike, self.color, self.vert, self.charset, self.family, self.minor, self.outline).hash(h);
        (self.shadow, self.condense, self.extend).hash(h);
    }
}

impl Default for Font {
    fn default() -> Self {
        Font {
            name: crate::DEFAULT_FONT.into(),
            size: crate::DEFAULT_FONT_SIZE,
            bold: false,
            italic: false,
            underline: Underline::None,
            strike: false,
            color: Color::Auto,
            vert: VertAlign::Baseline,
            charset: None,
            family: None,
            minor: true,
            outline: false,
            shadow: false,
            condense: false,
            extend: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PatternType {
    #[default]
    None,
    Solid,
    Gray50,
    Gray75,
    Gray25,
    Gray125,
    Gray0625,
    DarkHorizontal,
    DarkVertical,
    DarkDown,
    DarkUp,
    DarkGrid,
    DarkTrellis,
    LightHorizontal,
    LightVertical,
    LightDown,
    LightUp,
    LightGrid,
    LightTrellis,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fill {
    pub pattern: PatternType,
    /// Pattern foreground (the solid colour for `Solid`).
    pub fg: Color,
    pub bg: Color,
}

impl Fill {
    pub fn solid(c: Color) -> Fill {
        Fill { pattern: PatternType::Solid, fg: c, bg: Color::Auto }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BorderStyle {
    #[default]
    None,
    Thin,
    Medium,
    Thick,
    Dashed,
    Dotted,
    Double,
    Hair,
    MediumDashed,
    DashDot,
    MediumDashDot,
    DashDotDot,
    MediumDashDotDot,
    SlantDashDot,
}

impl BorderStyle {
    pub fn width(&self) -> f32 {
        match self {
            BorderStyle::None => 0.0,
            BorderStyle::Hair | BorderStyle::Thin | BorderStyle::Dashed | BorderStyle::Dotted | BorderStyle::DashDot | BorderStyle::DashDotDot => 1.0,
            BorderStyle::Medium
            | BorderStyle::MediumDashed
            | BorderStyle::MediumDashDot
            | BorderStyle::MediumDashDotDot
            | BorderStyle::SlantDashDot => 2.0,
            BorderStyle::Thick | BorderStyle::Double => 3.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BorderLine {
    pub style: BorderStyle,
    pub color: Color,
}

impl BorderLine {
    pub fn thin() -> BorderLine {
        BorderLine { style: BorderStyle::Thin, color: Color::Auto }
    }
    pub fn is_none(&self) -> bool {
        self.style == BorderStyle::None
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Borders {
    pub left: BorderLine,
    pub right: BorderLine,
    pub top: BorderLine,
    pub bottom: BorderLine,
    pub diag_down: BorderLine,
    pub diag_up: BorderLine,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HAlign {
    #[default]
    General,
    Left,
    Center,
    Right,
    Fill,
    Justify,
    CenterAcross,
    Distributed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VAlign {
    Top,
    Center,
    #[default]
    Bottom,
    Justify,
    Distributed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReadingOrder {
    #[default]
    Context,
    LeftToRight,
    RightToLeft,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Alignment {
    pub h: HAlign,
    pub v: VAlign,
    pub wrap: bool,
    pub shrink: bool,
    pub indent: u8,
    /// Degrees -90..=90, or 255 for vertical stacked text.
    pub rotation: i16,
    /// Unspecified inherits in differential styles and uses context for ordinary cells.
    #[serde(default)]
    pub reading_order: Option<ReadingOrder>,
    /// Space between the cell's edges and its text, left, right, top, bottom, in hundredths
    /// of a point; `None` where the file stated none (the application's own). An OpenDocument
    /// cell's padding; Excel has none. Not drawn yet.
    #[serde(default, skip_serializing_if = "Alignment::no_padding")]
    pub padding: [Option<u16>; 4],
}

impl Alignment {
    fn no_padding(p: &[Option<u16>; 4]) -> bool {
        p.iter().all(Option::is_none)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Protection {
    pub locked: bool,
    pub hidden: bool,
}

impl Default for Protection {
    fn default() -> Self {
        Protection { locked: true, hidden: false }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Style {
    pub font: Font,
    pub fill: Fill,
    pub borders: Borders,
    pub align: Alignment,
    /// Number format code and, for locale-dependent XLSX built-ins, its original file ID.
    #[serde(flatten)]
    pub num_fmt: NumFmt,
    pub protection: Protection,
    /// Differential formats only.
    #[serde(default)]
    pub dxf_stated: DxfStated,
}

/// The parts a differential format states at a value its `Style` can't tell from unset: a dxf's
/// default parts are unset, so a bold turned off, a face, a size or a protection that matches the
/// defaults would otherwise read as nothing. The values are the style's own; this records that
/// the format states them, and only where they match the defaults, so a format built in the app
/// and the same format read back from a file stay equal.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DxfStated {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    /// Outlined letters turned off (`<outline val="0"/>`). Defaulted so JSON saved before it opens.
    #[serde(default)]
    pub outline: bool,
    /// The corresponding font effect explicitly stated off, rather than absent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shadow: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub condense: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub extend: bool,
    pub underline: bool,
    pub size: bool,
    pub name: bool,
    /// `<scheme val>`: the theme font the face follows (`major`, `minor` or `none`).
    pub scheme: Option<String>,
    pub protection: bool,
}

/// The custom table and PivotTable styles read from a file (`<tableStyles>` in `xl/styles.xml`).
/// Each differential format is held once in `formats`, however many style elements name it, so a
/// file can't make the workbook grow by naming one format many times. Workbook snapshots (an undo
/// entry, a copy made for a cell edit) share both lists until one of them changes them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CustomTableStyles {
    pub formats: Arc<Vec<Style>>,
    pub styles: Arc<Vec<CustomTableStyle>>,
}

/// One custom style (`<tableStyle>`): each part it styles, by the file's element name
/// (`wholeTable`, `headerRow`, `totalRow`, `pageFieldLabels`, …), with the index of its
/// differential format in [`CustomTableStyles::formats`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CustomTableStyle {
    pub name: String,
    /// The style may be applied to a PivotTable (`pivot`, on unless the file turns it off).
    pub pivot: bool,
    pub elements: Vec<(String, u32)>,
    /// How many lines or columns a stripe part (`firstRowStripe`, `secondColumnStripe`, …) covers,
    /// for each stripe the file gives a size other than 1.
    #[serde(default)]
    pub stripe_sizes: Vec<(String, u32)>,
}

impl CustomTableStyles {
    pub fn is_empty(&self) -> bool {
        self.styles.is_empty()
    }

    /// Adds a style whose parts have formats of their own. The lists are copied first when another
    /// snapshot shares them.
    pub fn push(&mut self, name: impl Into<String>, pivot: bool, elements: Vec<(String, Style)>) {
        let formats = Arc::make_mut(&mut self.formats);
        let mut indexed = Vec::with_capacity(elements.len());
        for (kind, format) in elements {
            indexed.push((kind, formats.len() as u32));
            formats.push(format);
        }
        Arc::make_mut(&mut self.styles).push(CustomTableStyle { name: name.into(), pivot, elements: indexed, stripe_sizes: Vec::new() });
    }

    /// Whether both hold the same lists, with no copy made between them.
    pub fn shares(&self, other: &CustomTableStyles) -> bool {
        Arc::ptr_eq(&self.formats, &other.formats) && Arc::ptr_eq(&self.styles, &other.styles)
    }

    /// A rough size of the lists in memory, for the undo budget: each format and style as JSON,
    /// which holds every name and colour, plus its struct.
    pub fn estimated_bytes(&self) -> usize {
        /// Counts the bytes written to it.
        struct Count(usize);
        impl std::io::Write for Count {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0 = self.0.saturating_add(buf.len());
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut json = Count(0);
        // Writing to a counter fails only for a value JSON can't hold, which a style never is.
        let _ = serde_json::to_writer(&mut json, self);
        json.0
            .saturating_add(self.formats.len().saturating_mul(std::mem::size_of::<Style>()))
            .saturating_add(self.styles.len().saturating_mul(std::mem::size_of::<CustomTableStyle>()))
    }

    /// The style named `name` that may be applied to a PivotTable.
    pub fn pivot_style(&self, name: &str) -> Option<&CustomTableStyle> {
        self.styles.iter().find(|s| s.pivot && s.name == name)
    }

    /// How many lines or columns `style`'s stripe part `kind` covers (1 unless the file says more).
    pub fn stripe_size(style: &CustomTableStyle, kind: &str) -> u32 {
        style.stripe_sizes.iter().find(|(k, _)| k == kind).map_or(1, |(_, n)| *n)
    }

    /// The format of `style`'s part named `kind`, if the style sets one.
    pub fn element(&self, style: &CustomTableStyle, kind: &str) -> Option<&Style> {
        let (_, format) = style.elements.iter().find(|(k, _)| k == kind)?;
        self.formats.get(*format as usize)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NumFmt {
    // Keep the existing string field in serialized styles.
    #[serde(rename = "num_fmt")]
    code: Arc<str>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "locale_builtin_id")]
    xlsx_builtin_num_fmt: Option<u8>,
}

/// Reads the kept XLSX ID, refusing one outside the locale-dependent set (27–36, 50–58).
fn locale_builtin_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u8>, D::Error> {
    let id = Option::<u8>::deserialize(d)?;
    match id {
        Some(id) if !NumFmt::is_locale_xlsx_builtin(id) => {
            Err(serde::de::Error::custom(format!("xlsx_builtin_num_fmt must be a locale-dependent XLSX ID (27–36 or 50–58), not {id}")))
        }
        _ => Ok(id),
    }
}

impl Default for NumFmt {
    fn default() -> Self {
        Self::new("General")
    }
}

impl NumFmt {
    pub fn new(s: &str) -> NumFmt {
        NumFmt { code: Arc::from(s), xlsx_builtin_num_fmt: None }
    }

    pub fn as_str(&self) -> &str {
        &self.code
    }

    /// The shared display code used by equivalent file formats.
    pub fn shared_code(&self) -> &Arc<str> {
        &self.code
    }

    fn is_locale_xlsx_builtin(id: u8) -> bool {
        matches!(id, 27..=36 | 50..=58)
    }

    /// Keep the file's implied locale-dependent format independently of its display fallback.
    pub fn with_xlsx_builtin_id(mut self, id: u32) -> Self {
        self.xlsx_builtin_num_fmt = u8::try_from(id).ok().filter(|&id| Self::is_locale_xlsx_builtin(id));
        self
    }

    pub fn xlsx_builtin_id(&self) -> Option<u32> {
        self.xlsx_builtin_num_fmt.filter(|&id| Self::is_locale_xlsx_builtin(id)).map(u32::from)
    }

    /// Whether this is ordinary General. An explicit XLSX format may also display as General.
    pub fn is_general(&self) -> bool {
        self.as_str() == "General" && self.xlsx_builtin_id().is_none()
    }
}

/// Interned styles. Index 0 is the default (Normal) style.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StyleTable {
    styles: Vec<Style>,
    #[serde(skip)]
    index: HashMap<Style, StyleId>,
}

impl Default for StyleTable {
    fn default() -> Self {
        let d = Style::default();
        let mut index = HashMap::new();
        index.insert(d.clone(), StyleId::DEFAULT);
        StyleTable { styles: vec![d], index }
    }
}

impl StyleTable {
    /// A table whose default (Normal) style is `normal`, such as a file's own Normal font.
    pub fn with_default(normal: Style) -> Self {
        let mut index = HashMap::new();
        index.insert(normal.clone(), StyleId::DEFAULT);
        StyleTable { styles: vec![normal], index }
    }
    pub fn get(&self, id: StyleId) -> &Style {
        self.styles.get(id.0 as usize).or_else(|| self.styles.first()).unwrap_or(&DEFAULT_STYLE)
    }
    pub fn intern(&mut self, s: Style) -> StyleId {
        if self.index.is_empty() && !self.styles.is_empty() {
            self.rebuild_index();
        }
        if let Some(id) = self.index.get(&s) {
            return *id;
        }
        let id = StyleId(self.styles.len() as u32);
        self.index.insert(s.clone(), id);
        self.styles.push(s);
        id
    }
    /// The style `id` changed by `f`, interned.
    pub fn derive(&mut self, id: StyleId, f: impl FnOnce(&mut Style)) -> StyleId {
        let mut s = self.get(id).clone();
        f(&mut s);
        self.intern(s)
    }
    pub fn len(&self) -> usize {
        self.styles.len()
    }
    pub fn is_empty(&self) -> bool {
        self.styles.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = (StyleId, &Style)> {
        self.styles.iter().enumerate().map(|(i, s)| (StyleId(i as u32), s))
    }
    pub fn rebuild_index(&mut self) {
        self.index = self.styles.iter().enumerate().map(|(i, s)| (s.clone(), StyleId(i as u32))).collect();
    }
}

static DEFAULT_STYLE: std::sync::LazyLock<Style> = std::sync::LazyLock::new(Style::default);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_builtin_number_formats_keep_the_style_json_code_and_distinct_identity() {
        let plain = Style::default();
        let mut json = serde_json::to_value(&plain).unwrap();
        assert_eq!(json["num_fmt"], "General");
        assert!(json.get("xlsx_builtin_num_fmt").is_none());
        assert_eq!(serde_json::from_value::<Style>(json.clone()).unwrap(), plain);

        json["xlsx_builtin_num_fmt"] = 58.into();
        let stored: Style = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&stored).unwrap(), json);
        assert_eq!(stored.num_fmt.as_str(), "General");
        assert!(!stored.num_fmt.is_general());
        let mut styles = StyleTable::default();
        let id = styles.intern(stored.clone());
        assert_ne!(id, StyleId::DEFAULT);
        assert_ne!(id, styles.derive(id, |s| s.num_fmt = NumFmt::default().with_xlsx_builtin_id(27)));
        assert_eq!(styles.derive(id, |s| s.num_fmt = NumFmt::new("General")), StyleId::DEFAULT);

        // An ID outside the locale-dependent set is refused rather than stored and echoed.
        for bad in [14, 0, 26, 37, 49, 59, 164] {
            json["xlsx_builtin_num_fmt"] = bad.into();
            assert!(serde_json::from_value::<Style>(json.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn reading_order_defaults_for_older_json_and_distinguishes_styles() {
        let align: Alignment = serde_json::from_str(r#"{"h":"General","v":"Bottom","wrap":false,"shrink":false,"indent":0,"rotation":0}"#).unwrap();
        assert_eq!(align.reading_order, None);
        let mut styles = StyleTable::default();
        let context = styles.derive(StyleId::DEFAULT, |s| s.align.reading_order = Some(ReadingOrder::Context));
        let ltr = styles.derive(StyleId::DEFAULT, |s| s.align.reading_order = Some(ReadingOrder::LeftToRight));
        let rtl = styles.derive(StyleId::DEFAULT, |s| s.align.reading_order = Some(ReadingOrder::RightToLeft));
        assert_ne!(ltr, rtl);
        assert_ne!(context, StyleId::DEFAULT);
        assert_ne!(context, ltr);
        assert_ne!(context, rtl);
        assert_ne!(ltr, StyleId::DEFAULT);
        assert_ne!(rtl, StyleId::DEFAULT);
        assert_eq!(styles.derive(ltr, |s| s.align.reading_order = Some(ReadingOrder::RightToLeft)), rtl);
        assert_eq!(styles.derive(rtl, |s| s.align.reading_order = Some(ReadingOrder::Context)), context);
        assert_eq!(styles.derive(context, |s| s.align.reading_order = None), StyleId::DEFAULT);
    }

    #[test]
    fn interning() {
        let mut t = StyleTable::default();
        let bold = t.derive(StyleId::DEFAULT, |s| s.font.bold = true);
        assert_ne!(bold, StyleId::DEFAULT);
        assert_eq!(t.derive(StyleId::DEFAULT, |s| s.font.bold = true), bold);
        assert_eq!(t.derive(bold, |s| s.font.bold = false), StyleId::DEFAULT);
        assert_eq!(t.len(), 2);
        assert!(!t.get(StyleId(999)).font.bold);
    }

    /// Font effects distinguish interned styles and survive native JSON.
    #[test]
    fn font_effects_make_distinct_styles() -> Result<(), Box<dyn std::error::Error>> {
        use serde_json::Value::Bool;

        type Effect = (&'static str, fn(&mut Font, bool), fn(&mut DxfStated));
        let effects: [Effect; 4] = [
            ("outline", |f, on| f.outline = on, |d| d.outline = true),
            ("shadow", |f, on| f.shadow = on, |d| d.shadow = true),
            ("condense", |f, on| f.condense = on, |d| d.condense = true),
            ("extend", |f, on| f.extend = on, |d| d.extend = true),
        ];
        for (name, set, state_off) in effects {
            let mut t = StyleTable::default();
            let effect = t.derive(StyleId::DEFAULT, |s| set(&mut s.font, true));
            assert_ne!(effect, StyleId::DEFAULT, "{name}");
            let mut font = Font::default();
            set(&mut font, true);
            assert_ne!(font, Font::default(), "{name}");
            assert_eq!(t.derive(effect, |s| set(&mut s.font, false)), StyleId::DEFAULT, "{name}");

            let off_value = Bool(false);
            let default_flag = (name == "outline").then_some(&off_value);
            let mut default_font = serde_json::to_value(Font::default())?;
            let mut default_presence = serde_json::to_value(DxfStated::default())?;
            assert_eq!(default_font.get(name), default_flag, "{name}");
            assert_eq!(default_presence.get(name), default_flag, "{name}");
            default_font.as_object_mut().ok_or("font object")?.remove(name);
            default_presence.as_object_mut().ok_or("differential presence object")?.remove(name);
            assert_eq!(serde_json::from_value::<Font>(default_font.clone())?, Font::default(), "{name}");
            assert_eq!(serde_json::from_value::<DxfStated>(default_presence.clone())?, DxfStated::default(), "{name}");
            default_font.as_object_mut().ok_or("font object")?.insert(name.into(), Bool(false));
            default_presence.as_object_mut().ok_or("differential presence object")?.insert(name.into(), Bool(false));
            assert_eq!(serde_json::from_value::<Font>(default_font)?, Font::default(), "{name}");
            assert_eq!(serde_json::from_value::<DxfStated>(default_presence)?, DxfStated::default(), "{name}");

            let on = serde_json::to_value(&font)?;
            assert_eq!(on.get(name), Some(&Bool(true)), "{name}");
            assert_eq!(serde_json::from_value::<Font>(on)?, font, "{name}");

            // Differential off is represented by a false value and a true presence flag.
            let mut off = Style::default();
            state_off(&mut off.dxf_stated);
            let saved_off = serde_json::to_value(&off)?;
            assert_eq!(saved_off["font"].get(name), default_flag, "{name}");
            assert_eq!(saved_off["dxf_stated"].get(name), Some(&Bool(true)), "{name}");
            assert_eq!(serde_json::from_value::<Style>(saved_off)?, off, "{name}");
        }
        Ok(())
    }

    #[test]
    fn padding_keeps_styles_apart_and_survives_json() -> Result<(), Box<dyn std::error::Error>> {
        let mut t = StyleTable::default();
        let padded = t.derive(StyleId::DEFAULT, |s| s.align.padding = [Some(10), None, Some(0), Some(65535)]);
        let other = t.derive(StyleId::DEFAULT, |s| s.align.padding = [Some(10), None, Some(0), Some(1)]);
        assert_ne!(padded, StyleId::DEFAULT);
        assert_ne!(padded, other);
        assert_eq!(t.derive(StyleId::DEFAULT, |s| s.align.padding = [Some(10), None, Some(0), Some(65535)]), padded);
        assert_eq!(t.derive(padded, |s| s.align.padding = [None; 4]), StyleId::DEFAULT);

        let style = t.get(padded).clone();
        let json = serde_json::to_string(&style)?;
        assert!(json.contains("padding"), "{json}");
        assert_eq!(serde_json::from_str::<Style>(&json)?, style);

        // No padding: nothing written, and JSON written before the field existed still reads.
        let plain = serde_json::to_string(&Alignment::default())?;
        assert!(!plain.contains("padding"), "{plain}");
        assert_eq!(serde_json::from_str::<Alignment>(&plain)?, Alignment::default());
        Ok(())
    }

    #[test]
    fn a_theme_saved_before_per_script_fonts_still_opens() -> Result<(), Box<dyn std::error::Error>> {
        let mut json = serde_json::to_value(Theme::default())?;
        let fields = json.as_object_mut().ok_or("none")?;
        assert!(fields.remove("major_font_scripts").is_some() && fields.remove("minor_font_scripts").is_some());
        assert_eq!(serde_json::from_value::<Theme>(json)?, Theme::default());
        Ok(())
    }

    #[test]
    fn colors() -> Result<(), Box<dyn std::error::Error>> {
        let th = Theme::default();
        assert_eq!(Color::from_hex("#FF0000").ok_or("none")?.resolve(&th), Some([255, 0, 0]));
        assert_eq!(Color::from_hex("FF00FF00").ok_or("none")?.resolve(&th), Some([0, 255, 0]));
        assert_eq!(Color::Theme(0, -500).resolve(&th), Some([128, 128, 128]));
        assert_eq!(Color::Theme(1, 500).resolve(&th), Some([128, 128, 128]));
        assert_eq!(Color::Auto.resolve(&th), None);
        Ok(())
    }

    #[test]
    fn theme_json_keeps_ea_and_cs_and_reads_old_json() -> Result<(), Box<dyn std::error::Error>> {
        // JSON written before the ea/cs fields existed still deserializes (`serde(default)`).
        let mut old = serde_json::to_value(Theme::default())?;
        let obj = old.as_object_mut().ok_or("none")?;
        for key in ["major_font_ea", "minor_font_ea", "major_font_cs", "minor_font_cs"] {
            assert!(obj.remove(key).is_some(), "the default theme serializes {key}");
        }
        assert_eq!(serde_json::from_value::<Theme>(old)?, Theme::default());

        // Set fields serialize and come back.
        let t = Theme {
            major_font_ea: "游ゴシック".into(),
            minor_font_ea: "ＭＳ Ｐゴシック".into(),
            major_font_cs: "Arial".into(),
            minor_font_cs: "Times New Roman".into(),
            ..Theme::default()
        };
        let json = serde_json::to_string(&t)?;
        assert!(json.contains("major_font_ea") && json.contains("游ゴシック"), "{json}");
        assert_eq!(serde_json::from_str::<Theme>(&json)?, t);
        Ok(())
    }
}
