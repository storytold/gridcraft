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

/// A gradient stop: `position` is 0..=1 across the gradient.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    pub position: f64,
    pub color: Color,
}

impl Eq for GradientStop {}

/// Hashes a float field by value: `-0.0 == 0.0`, so equal stops and kinds must hash the same
/// bits even when a literal or JSON input bypasses [`GradientFill::new`]'s normalisation.
fn hash_f64(v: f64, h: &mut impl Hasher) {
    (if v == 0.0 { 0.0 } else { v }).to_bits().hash(h);
}

impl Hash for GradientStop {
    fn hash<H: Hasher>(&self, h: &mut H) {
        hash_f64(self.position, h);
        self.color.hash(h);
    }
}

/// A linear or path gradient. Positions and convergence values are clamped to 0..=1;
/// linear degrees are normalised to 0..360. Degrees follow SpreadsheetML: 0 = left-to-right,
/// 90 = top-to-bottom, measured clockwise from the horizontal axis.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum GradientKind {
    Linear { degree: f64 },
    Path { left: f64, right: f64, top: f64, bottom: f64 },
}

impl Eq for GradientKind {}

impl Hash for GradientKind {
    fn hash<H: Hasher>(&self, h: &mut H) {
        match self {
            GradientKind::Linear { degree } => {
                0u8.hash(h);
                hash_f64(*degree, h);
            }
            GradientKind::Path { left, right, top, bottom } => {
                1u8.hash(h);
                hash_f64(*left, h);
                hash_f64(*right, h);
                hash_f64(*top, h);
                hash_f64(*bottom, h);
            }
        }
    }
}

impl Default for GradientKind {
    fn default() -> Self {
        GradientKind::Linear { degree: 0.0 }
    }
}

impl GradientKind {
    fn normalized(self) -> GradientKind {
        match self {
            GradientKind::Linear { degree } => {
                // `+ 0.0` turns `-0.0` into `+0.0`: the two compare equal but hash differently.
                GradientKind::Linear { degree: if degree.is_finite() { degree.rem_euclid(360.0) + 0.0 } else { 0.0 } }
            }
            GradientKind::Path { mut left, mut right, mut top, mut bottom } => {
                let clamp = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) + 0.0 } else { 0.5 };
                // Each edge is an inner-rectangle coordinate of its own: SpreadsheetML allows
                // `left="0.8" right="0.2"`, so the pair must not be reordered or the file would
                // be saved with different convergence values than it was read with. Sampling
                // takes the two edges as a span (`position`).
                left = clamp(left);
                right = clamp(right);
                top = clamp(top);
                bottom = clamp(bottom);
                GradientKind::Path { left, right, top, bottom }
            }
        }
    }

    /// Whether this kind already holds exactly the bits [`GradientKind::normalized`] produces.
    fn is_normalized(self) -> bool {
        match self {
            GradientKind::Linear { degree } => {
                let norm = if degree.is_finite() { degree.rem_euclid(360.0) + 0.0 } else { 0.0 };
                degree.to_bits() == norm.to_bits()
            }
            GradientKind::Path { left, right, top, bottom } => {
                let norm = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) + 0.0 } else { 0.5 };
                left.to_bits() == norm(left).to_bits()
                    && right.to_bits() == norm(right).to_bits()
                    && top.to_bits() == norm(top).to_bits()
                    && bottom.to_bits() == norm(bottom).to_bits()
            }
        }
    }
}

/// A cell gradient fill. Excel writes these as `<gradientFill>` and the UI exposes one or two
/// endpoint colours, but the model keeps every stop so imported files round-trip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientFill {
    pub kind: GradientKind,
    pub stops: Vec<GradientStop>,
}

impl Eq for GradientFill {}

impl Hash for GradientFill {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.kind.hash(h);
        self.stops.hash(h);
    }
}

impl GradientFill {
    pub fn new(kind: GradientKind, stops: Vec<GradientStop>) -> GradientFill {
        let mut stops: Vec<GradientStop> = stops
            .into_iter()
            .filter(|s| s.position.is_finite())
            // `+ 0.0` normalises `-0.0`: equality treats them as equal, so `Hash` must too.
            .map(|s| GradientStop { position: s.position.clamp(0.0, 1.0) + 0.0, color: s.color })
            .collect();
        stops.sort_by(|a, b| a.position.partial_cmp(&b.position).unwrap_or(std::cmp::Ordering::Equal));
        // The schema allows zero `<stop>` elements. Keep the empty list so the gradient's kind
        // (a degree or path focus) still round-trips instead of the fill disappearing.
        GradientFill { kind: kind.normalized(), stops }
    }

    /// Whether the kind and stops already satisfy [`GradientFill::new`]'s normalization.
    pub fn is_normalized(&self) -> bool {
        self.kind.is_normalized()
            && self.stops.iter().enumerate().all(|(i, stop)| {
                stop.position.is_finite()
                    && (0.0..=1.0).contains(&stop.position)
                    && !(stop.position == 0.0 && stop.position.is_sign_negative())
                    && i.checked_sub(1).is_none_or(|p| self.stops[p].position <= stop.position)
            })
    }

    pub fn linear(degree: f64, stops: Vec<GradientStop>) -> GradientFill {
        GradientFill::new(GradientKind::Linear { degree }, stops)
    }

    pub fn path(left: f64, right: f64, top: f64, bottom: f64, stops: Vec<GradientStop>) -> GradientFill {
        GradientFill::new(GradientKind::Path { left, right, top, bottom }, stops)
    }

    pub fn is_linear(&self) -> bool {
        matches!(self.kind, GradientKind::Linear { .. })
    }

    /// Resolved stops in position order, with automatic colours as black.
    pub fn resolved_stops(&self, theme: &Theme) -> Vec<(f64, [u8; 3])> {
        self.stops.iter().map(|s| (s.position, s.color.resolve(theme).unwrap_or([0, 0, 0]))).collect()
    }

    /// Samples the gradient at normalised cell coordinates (`u` right, `v` down).
    pub fn sample(&self, u: f64, v: f64, theme: &Theme) -> Option<[u8; 3]> {
        let stops = self.resolved_stops(theme);
        self.sample_resolved(&stops, u, v)
    }

    /// Samples against stops already resolved for the theme. Rendering paths call this with one
    /// `resolved_stops` per cell instead of resolving (and allocating) for every vertex.
    pub fn sample_resolved(&self, stops: &[(f64, [u8; 3])], u: f64, v: f64) -> Option<[u8; 3]> {
        self.sample_at(stops, self.position(u, v))
    }

    /// Samples already-resolved stops at the gradient position `t` (0..=1). Renderers that
    /// tessellate in position space use this instead of mapping cell coordinates first.
    pub fn sample_at(&self, stops: &[(f64, [u8; 3])], t: f64) -> Option<[u8; 3]> {
        let first = stops.first()?;
        let last = stops.last()?;
        let t = t.clamp(0.0, 1.0);
        if t <= first.0 {
            return Some(first.1);
        }
        if t >= last.0 {
            return Some(last.1);
        }
        // `stops` is position-ordered (see `resolved_stops`): the first stop at or past `t`
        // selects the segment in O(log n) instead of scanning every stop for each sample. The
        // endpoint returns above keep `next` inside `1..stops.len()`.
        let next = stops.partition_point(|&(position, _)| position < t);
        let (a, ca) = stops[next - 1];
        let (b, cb) = stops[next];
        let f = if b > a { (t - a) / (b - a) } else { 0.0 };
        Some([
            (ca[0] as f64 + (cb[0] as f64 - ca[0] as f64) * f).round() as u8,
            (ca[1] as f64 + (cb[1] as f64 - ca[1] as f64) * f).round() as u8,
            (ca[2] as f64 + (cb[2] as f64 - ca[2] as f64) * f).round() as u8,
        ])
    }

    /// The gradient position (0..=1) at normalised cell coordinates.
    pub fn position(&self, u: f64, v: f64) -> f64 {
        let (u, v) = (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
        match self.kind {
            GradientKind::Linear { degree } => {
                let angle = degree.to_radians();
                // SpreadsheetML measures `degree` clockwise from the horizontal axis, with v
                // down: 0 = left-to-right, 90 = top-to-bottom.
                let (dx, dy) = (angle.cos(), angle.sin());
                let lo = dx.min(0.0) + dy.min(0.0);
                let hi = dx.max(0.0) + dy.max(0.0);
                if hi > lo {
                    let t = ((u * dx + v * dy - lo) / (hi - lo)).clamp(0.0, 1.0);
                    // sin/cos of right angles leave a tiny epsilon at the endpoints.
                    if t < 1e-12 {
                        0.0
                    } else if 1.0 - t < 1e-12 {
                        1.0
                    } else {
                        t
                    }
                } else {
                    0.0
                }
            }
            GradientKind::Path { left, right, top, bottom } => {
                let edge = |value: f64, lo: f64, hi: f64| {
                    if value < lo {
                        (lo - value) / lo
                    } else if value > hi {
                        (value - hi) / (1.0 - hi)
                    } else {
                        0.0
                    }
                };
                // Crossed edges (`left > right`) still name the inner rectangle's two sides, so
                // the span between them is the focus area either way.
                edge(u, left.min(right), left.max(right)).max(edge(v, top.min(bottom), top.max(bottom))).clamp(0.0, 1.0)
            }
        }
    }
}

/// A gradient fill shared between styles with its content hash cached at construction. Interned
/// styles are hashed by value on every lookup; hashing the cached fingerprint keeps that lookup
/// O(1) even when a file fill has thousands of stops, while equality still compares the full
/// gradient so separately allocated equal stops stay equal.
#[derive(Clone)]
pub struct SharedGradient(Arc<SharedGradientInner>);

struct SharedGradientInner {
    gradient: GradientFill,
    fingerprint: u64,
}

/// Hashes the complete gradient once with a fixed-seed hasher, so equal values in separate
/// allocations compute the same fingerprint.
fn gradient_fingerprint(g: &GradientFill) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    g.hash(&mut h);
    h.finish()
}

impl SharedGradient {
    pub fn new(gradient: GradientFill) -> SharedGradient {
        let fingerprint = gradient_fingerprint(&gradient);
        SharedGradient(Arc::new(SharedGradientInner { gradient, fingerprint }))
    }

    /// Whether both handles share one allocation.
    pub fn ptr_eq(&self, other: &SharedGradient) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl From<GradientFill> for SharedGradient {
    fn from(gradient: GradientFill) -> SharedGradient {
        SharedGradient::new(gradient)
    }
}

impl std::ops::Deref for SharedGradient {
    type Target = GradientFill;
    fn deref(&self) -> &GradientFill {
        &self.0.gradient
    }
}

impl PartialEq for SharedGradient {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || (self.0.fingerprint == other.0.fingerprint && self.0.gradient == other.0.gradient)
    }
}

impl Eq for SharedGradient {}

impl Hash for SharedGradient {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.0.fingerprint.hash(h);
    }
}

impl std::fmt::Debug for SharedGradient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.gradient.fmt(f)
    }
}

impl Serialize for SharedGradient {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.gradient.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SharedGradient {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(SharedGradient::new(GradientFill::deserialize(deserializer)?))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fill {
    pub pattern: PatternType,
    /// Pattern foreground (the solid colour for `Solid`).
    pub fg: Color,
    pub bg: Color,
    /// When set, this is a gradient fill and `pattern` is `None`. Shared (`Arc`) so the many
    /// formats that reference one file fill do not each keep a copy of its stop list, and with
    /// its fingerprint cached so hashing a style stays O(1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient: Option<SharedGradient>,
}

impl Fill {
    pub fn solid(c: Color) -> Fill {
        Fill { pattern: PatternType::Solid, fg: c, bg: Color::Auto, gradient: None }
    }

    pub fn gradient(kind: GradientKind, stops: Vec<GradientStop>) -> Fill {
        Fill { pattern: PatternType::None, fg: Color::Auto, bg: Color::Auto, gradient: Some(SharedGradient::new(GradientFill::new(kind, stops))) }
    }

    pub fn is_set(&self) -> bool {
        self.gradient.is_some() || self.pattern != PatternType::None
    }

    pub fn is_gradient(&self) -> bool {
        self.gradient.is_some()
    }

    /// The colour a colour filter compares and a colour sort orders by: a gradient's first stop,
    /// a solid or pattern fill's foreground, and `Auto` for no fill. `normalize` sets `fg` to
    /// `Auto` on a gradient, so reading `fg` alone would make every gradient match nothing.
    pub fn color(&self) -> Color {
        match &self.gradient {
            Some(g) => g.stops.first().map_or(Color::Auto, |s| s.color),
            None => self.fg,
        }
    }

    /// The colour a swatch or non-gradient fallback (HTML export) should show: the first stop for
    /// a gradient, the foreground for a pattern/solid, and `None` for no fill. An automatic stop
    /// previews as the black `resolved_stops` renders it, so a swatch never disagrees with the grid.
    pub fn preview_color(&self, theme: &Theme) -> Option<[u8; 3]> {
        if let Some(g) = &self.gradient {
            g.stops.first().map(|s| s.color.resolve(theme).unwrap_or([0, 0, 0]))
        } else if self.pattern != PatternType::None {
            self.fg.resolve(theme)
        } else {
            None
        }
    }

    /// Repairs values that arrived through JSON: clamps and orders gradient stops and keeps a
    /// gradient and a pattern from both being active.
    pub fn normalize(&mut self) {
        if let Some(gradient) = self.gradient.take() {
            self.gradient =
                Some(if gradient.is_normalized() { gradient } else { SharedGradient::new(GradientFill::new(gradient.kind, gradient.stops.clone())) });
        }
        if self.gradient.is_some() {
            self.pattern = PatternType::None;
            self.fg = Color::Auto;
            self.bg = Color::Auto;
        }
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
    /// Applies [`Fill::normalize`] to every style: workbook JSON can arrive with gradient stops in
    /// file order and with a gradient and pattern both active.
    /// Repairs gradient fills and shares one handle between equal gradients in the table.
    pub fn normalize_fills(&mut self) -> HashMap<SharedGradient, SharedGradient> {
        let mut canonical = HashMap::new();
        for style in &mut self.styles {
            normalize_shared_gradient(style, &mut canonical);
        }
        canonical
    }
}

/// Normalizes a style's fill and replaces an equal gradient handle with the canonical one.
pub(crate) fn normalize_shared_gradient(style: &mut Style, canonical: &mut HashMap<SharedGradient, SharedGradient>) {
    style.fill.normalize();
    let Some(gradient) = style.fill.gradient.as_ref() else { return };
    if let Some(existing) = canonical.get(gradient) {
        style.fill.gradient = Some(existing.clone());
    } else {
        let gradient = gradient.clone();
        canonical.insert(gradient.clone(), gradient);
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

    #[test]
    fn gradient_sampling_and_normalisation() {
        let th = Theme::default();
        let stops = vec![GradientStop { position: 0.0, color: Color::Rgb(0x000000) }, GradientStop { position: 1.0, color: Color::Rgb(0xFFFFFF) }];
        let horizontal = GradientFill::linear(0.0, stops.clone());
        assert_eq!(horizontal.position(0.0, 0.5), 0.0);
        assert_eq!(horizontal.position(1.0, 0.5), 1.0);
        assert_eq!(horizontal.sample(0.5, 0.5, &th), Some([128, 128, 128]));

        // SpreadsheetML: 0 = left-to-right, 90 = top-to-bottom, 180 = right-to-left,
        // 270 = bottom-to-top.
        let vertical = GradientFill::linear(90.0, stops.clone());
        assert_eq!(vertical.position(0.5, 0.0), 0.0);
        assert_eq!(vertical.position(0.5, 1.0), 1.0);
        let right_to_left = GradientFill::linear(180.0, stops.clone());
        assert_eq!(right_to_left.position(0.0, 0.5), 1.0);
        assert_eq!(right_to_left.position(1.0, 0.5), 0.0);
        let bottom_to_top = GradientFill::linear(270.0, stops.clone());
        assert_eq!(bottom_to_top.position(0.5, 0.0), 1.0);
        assert_eq!(bottom_to_top.position(0.5, 1.0), 0.0);
        let down_right = GradientFill::linear(45.0, stops.clone());
        assert_eq!(down_right.position(0.0, 0.0), 0.0);
        assert_eq!(down_right.position(1.0, 1.0), 1.0);
        let down_left = GradientFill::linear(135.0, stops.clone());
        assert_eq!(down_left.position(1.0, 0.0), 0.0);
        assert_eq!(down_left.position(0.0, 1.0), 1.0);

        // Resolving once per cell must give the same samples as resolving per point.
        let resolved = horizontal.resolved_stops(&th);
        for (u, v) in [(0.0, 0.0), (0.25, 0.75), (0.5, 0.5), (1.0, 1.0)] {
            assert_eq!(horizontal.sample_resolved(&resolved, u, v), horizontal.sample(u, v, &th));
        }

        // Swatches and HTML fall back to the first gradient stop, then the solid foreground.
        let preview = Fill::gradient(
            GradientKind::Linear { degree: 90.0 },
            vec![GradientStop { position: 0.0, color: Color::Rgb(0xFF0000) }, GradientStop { position: 1.0, color: Color::Rgb(0x0000FF) }],
        );
        assert_eq!(preview.preview_color(&th), Some([255, 0, 0]));
        // A colour filter and a colour sort go by the same first stop, unresolved.
        assert_eq!(preview.color(), Color::Rgb(0xFF0000));
        assert_eq!(Fill::solid(Color::Rgb(0x00FF00)).color(), Color::Rgb(0x00FF00));
        assert_eq!(Fill::default().color(), Color::Auto);
        assert_eq!(Fill::solid(Color::Rgb(0x00FF00)).preview_color(&th), Some([0, 255, 0]));
        assert_eq!(Fill::default().preview_color(&th), None);
        // An automatic first stop previews as the black the renderer draws, not as no fill.
        let auto = Fill::gradient(GradientKind::Linear { degree: 0.0 }, vec![GradientStop { position: 0.0, color: Color::Auto }]);
        assert_eq!(auto.preview_color(&th), Some([0, 0, 0]));
        assert_eq!(auto.gradient.as_ref().unwrap().resolved_stops(&th), vec![(0.0, [0, 0, 0])]);

        let center = GradientFill::path(0.5, 0.5, 0.5, 0.5, stops);
        assert_eq!(center.position(0.5, 0.5), 0.0);
        assert_eq!(center.position(0.0, 0.5), 1.0);

        let mut fill = Fill::gradient(
            GradientKind::Linear { degree: 0.0 },
            vec![GradientStop { position: 2.0, color: Color::Rgb(0xFFFFFF) }, GradientStop { position: -1.0, color: Color::Rgb(0x000000) }],
        );
        fill.pattern = PatternType::Solid;
        fill.normalize();
        let g = fill.gradient.as_ref().unwrap();
        assert_eq!(g.stops.iter().map(|s| s.position).collect::<Vec<_>>(), vec![0.0, 1.0]);
        assert_eq!(fill.pattern, PatternType::None);
        assert_eq!(Fill::solid(Color::Rgb(0xFF0000)).gradient, None);
    }

    #[test]
    fn gradient_normalisation_agrees_with_hash() {
        let stop = |p: f64| GradientStop { position: p, color: Color::Rgb(0xFF0000) };
        let a = GradientFill::new(GradientKind::Linear { degree: -0.0 }, vec![stop(-0.0), stop(1.0)]);
        let b = GradientFill::new(GradientKind::Linear { degree: 0.0 }, vec![stop(0.0), stop(1.0)]);
        assert_eq!(a, b);
        assert_eq!(a.kind, GradientKind::Linear { degree: 0.0 });
        assert_eq!(a.stops[0].position.to_bits(), 0.0f64.to_bits());

        let path = GradientFill::new(GradientKind::Path { left: -0.0, right: 0.0, top: -0.0, bottom: 0.0 }, vec![stop(0.5)]);
        if let GradientKind::Path { left, right, top, bottom } = path.kind {
            assert_eq!(left.to_bits(), 0.0f64.to_bits());
            assert_eq!(top.to_bits(), 0.0f64.to_bits());
            assert_eq!(right.to_bits(), 0.0f64.to_bits());
            assert_eq!(bottom.to_bits(), 0.0f64.to_bits());
        }

        let fill = |g: GradientFill| Fill { pattern: PatternType::None, fg: Color::Auto, bg: Color::Auto, gradient: Some(g.into()) };
        let mut styles = StyleTable::default();
        let ia = styles.intern(Style { fill: fill(a), ..Style::default() });
        let ib = styles.intern(Style { fill: fill(b), ..Style::default() });
        assert_eq!(ia, ib, "equal fills must intern to one StyleId");
    }

    #[test]
    fn gradient_hashes_equal_literals_alike() {
        use std::hash::Hasher;
        let stop = |p: f64| GradientStop { position: p, color: Color::Rgb(0xFF0000) };
        // A literal (or JSON) fill bypasses `GradientFill::new`, so `Hash` itself must canonicalise.
        let a = GradientFill { kind: GradientKind::Path { left: -0.0, right: 0.0, top: -0.0, bottom: 0.0 }, stops: vec![stop(-0.0)] };
        let b = GradientFill { kind: GradientKind::Path { left: 0.0, right: -0.0, top: 0.0, bottom: -0.0 }, stops: vec![stop(0.0)] };
        assert_eq!(a, b);
        let hash = |g: &GradientFill| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            g.hash(&mut h);
            h.finish()
        };
        assert_eq!(hash(&a), hash(&b), "equal gradients must hash alike");
    }

    #[test]
    fn gradient_keeps_every_stop() {
        let stops = (0..100).map(|i| GradientStop { position: i as f64 / 99.0, color: Color::Rgb(0x010000 + i) }).collect();
        let g = GradientFill::new(GradientKind::Linear { degree: 0.0 }, stops);
        assert_eq!(g.stops.len(), 100);
    }

    #[test]
    fn a_gradient_is_normalised_when_a_workbook_is_loaded() {
        // Workbook JSON stores stops in whatever order the file had: descending positions used
        // to sample as a solid first stop instead of rendering from blue to red. Deserialising a
        // draft Style keeps its stop order (the Format Cells rows rely on that), so the JSON load
        // path repairs the styles explicitly.
        let mut wb = crate::Workbook::new();
        let raw = GradientFill {
            kind: GradientKind::Linear { degree: 450.0 },
            stops: vec![GradientStop { position: 1.0, color: Color::Rgb(0xFF0000) }, GradientStop { position: 0.0, color: Color::Rgb(0x0000FF) }],
        };
        let style = Style {
            fill: Fill { pattern: PatternType::None, fg: Color::Auto, bg: Color::Auto, gradient: Some(SharedGradient::new(raw)) },
            ..Style::default()
        };
        let id = wb.styles.intern(style.clone());
        wb.cell_styles.push(("Raw".into(), style));
        wb.normalize_styles();
        let g = wb.styles.get(id).fill.gradient.as_ref().expect("gradient fill");
        // The kind is normalised too: degree 450 renders as 90.
        assert_eq!(g.kind, GradientKind::Linear { degree: 90.0 });
        assert_eq!(g.stops.iter().map(|s| s.position).collect::<Vec<_>>(), vec![0.0, 1.0]);
        assert_eq!(g.stops[0].color, Color::Rgb(0x0000FF), "the stop at 0 comes first after normalisation");
        let th = Theme::default();
        let built = GradientFill::linear(
            90.0,
            vec![GradientStop { position: 0.0, color: Color::Rgb(0x0000FF) }, GradientStop { position: 1.0, color: Color::Rgb(0xFF0000) }],
        );
        assert_eq!(&**g, &built);
        assert_eq!(g.sample(0.25, 0.5, &th), built.sample(0.25, 0.5, &th));
        let named = wb.cell_styles[0].1.fill.gradient.as_ref().expect("named gradient");
        assert_eq!(named.stops[0].position, 0.0, "named cell styles are repaired too");

        // A draft deserialises without reordering so the editor's rows keep their stop identity.
        let draft: Fill = serde_json::from_str(
            r#"{"pattern":"None","fg":"Auto","bg":"Auto","gradient":{"kind":{"Linear":{"degree":0.0}},"stops":[{"position":1.0,"color":{"Rgb":16711680}},{"position":0.0,"color":{"Rgb":255}}]}}"#,
        )
        .unwrap();
        let draft = draft.gradient.expect("draft gradient");
        assert_eq!(draft.stops.iter().map(|s| s.position).collect::<Vec<_>>(), vec![1.0, 0.0]);
    }

    #[test]
    fn a_large_gradient_keeps_every_stop() {
        // A gradient with more stops than the renderers sample is still the file's gradient:
        // reading it must not drop the stop at 0.5, or saving would change the file.
        let total = 1025;
        let stops: Vec<GradientStop> = (0..total)
            .map(|i| GradientStop {
                position: i as f64 / (total - 1) as f64,
                color: Color::Rgb(if i == total / 2 { 0x00FF00 } else { 0x010000 + i as u32 }),
            })
            .collect();
        let g = GradientFill::linear(450.0, stops);
        assert_eq!(g.kind, GradientKind::Linear { degree: 90.0 });
        assert_eq!(g.stops.len(), total, "every stop is kept");
        let middle = g.stops.iter().find(|s| (s.position - 0.5).abs() < 1e-12).expect("the stop at 0.5 survives");
        assert_eq!(middle.color, Color::Rgb(0x00FF00));
        assert!(g.stops.windows(2).all(|w| w[0].position <= w[1].position));
    }

    #[test]
    fn sample_at_picks_the_segment_of_a_large_or_coincident_gradient() {
        // Coincident stops keep the left side's colour at the step, as the linear scan did.
        let coincident = [(0.0, [255, 0, 0]), (0.5, [255, 0, 0]), (0.5, [0, 0, 255]), (1.0, [0, 0, 255])];
        let unit = GradientFill::linear(0.0, vec![]);
        assert_eq!(unit.sample_at(&coincident, 0.5), Some([255, 0, 0]));
        assert_eq!(unit.sample_at(&coincident, 0.75), Some([0, 0, 255]));
        assert_eq!(unit.sample_at(&coincident, -1.0), Some([255, 0, 0]));
        assert_eq!(unit.sample_at(&coincident, 2.0), Some([0, 0, 255]));

        // A large imported gradient samples the segment around `t`, not a neighbouring one.
        let total = 10_000usize;
        let stops: Vec<GradientStop> = (0..total)
            .map(|i| GradientStop {
                position: i as f64 / (total - 1) as f64,
                color: if i == total / 2 { Color::Rgb(0x000000) } else { Color::Rgb(0xFFFFFF) },
            })
            .collect();
        let g = GradientFill::linear(0.0, stops);
        let th = Theme::default();
        let resolved = g.resolved_stops(&th);
        let at = |i: usize| i as f64 / (total - 1) as f64;
        assert_eq!(g.sample_at(&resolved, at(total / 2)), Some([0, 0, 0]), "the dark stop at the middle is sampled");
        let before_middle = g.sample_at(&resolved, (at(total / 2 - 1) + at(total / 2)) / 2.0).expect("sample before the middle");
        assert!(before_middle.iter().all(|&c| c == before_middle[0]) && (100..=200).contains(&before_middle[0]), "{before_middle:?}");
        assert_eq!(g.sample_at(&resolved, at(total / 2 + 1)), Some([255, 255, 255]));
        assert_eq!(g.sample_at(&resolved, 0.0), Some([255, 255, 255]));
        assert_eq!(g.sample_at(&resolved, 1.0), Some([255, 255, 255]));
    }

    #[test]
    fn shared_gradients_cache_the_fingerprint_of_every_stop() {
        let stops = |last: u32| -> Vec<GradientStop> {
            (0..100).map(|i| GradientStop { position: i as f64 / 99.0, color: Color::Rgb(if i == 99 { last } else { 0x010000 + i }) }).collect()
        };
        let a = SharedGradient::new(GradientFill::linear(0.0, stops(0x00FF00)));
        let b = SharedGradient::new(GradientFill::linear(0.0, stops(0x00FF00)));
        assert!(!a.ptr_eq(&b), "separate allocations stay separate handles");
        assert_eq!(a, b, "equal content in separate allocations compares equal");
        let hash = |g: &SharedGradient| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            g.hash(&mut h);
            h.finish()
        };
        assert_eq!(hash(&a), hash(&b), "equal content hashes alike across allocations");
        let c = SharedGradient::new(GradientFill::linear(0.0, stops(0x0000FF)));
        assert_ne!(a, c);
        assert_ne!(hash(&a), hash(&c), "the last stop is part of the fingerprint, not truncated");
        let clone = a.clone();
        assert!(a.ptr_eq(&clone) && a == clone);

        // Interning styles hashes the cached fingerprint, and a difference only at the last stop
        // is still a distinct style.
        let fill = |g: &SharedGradient| Style { fill: Fill { gradient: Some(g.clone()), ..Fill::default() }, ..Style::default() };
        let mut styles = StyleTable::default();
        let ia = styles.intern(fill(&a));
        let ib = styles.intern(fill(&b));
        let ic = styles.intern(fill(&c));
        assert_eq!(ia, ib, "equal fills intern to one StyleId");
        assert_ne!(ia, ic);
    }

    #[test]
    fn near_edge_path_focus_preserves_the_endpoint_colour() {
        let stop = |p: f64, color: Color| GradientStop { position: p, color };
        let g = GradientFill::path(1e-10, 1e-10, 0.5, 0.5, vec![stop(0.0, Color::Rgb(0)), stop(1.0, Color::Rgb(0xFFFFFF))]);
        assert_eq!(g.position(0.0, 0.5), 1.0, "a tiny focus edge still reaches the end colour at the cell edge");
        let stops = g.resolved_stops(&Theme::default());
        assert_eq!(g.sample_resolved(&stops, 0.0, 0.5), Some([255, 255, 255]));
    }

    #[test]
    fn path_gradient_keeps_crossed_convergence_coordinates() {
        let stop = |p: f64| GradientStop { position: p, color: Color::Rgb(0xFF0000) };
        // SpreadsheetML allows each edge independently: `left="0.8" right="0.2"` is a valid
        // focus rectangle, not an upside-down one, so the pair must survive normalisation.
        let g = GradientFill::path(0.8, 0.2, 0.9, 0.3, vec![stop(0.0), stop(1.0)]);
        assert_eq!(g.kind, GradientKind::Path { left: 0.8, right: 0.2, top: 0.9, bottom: 0.3 });
        // The two edges still bracket the focus area: its middle is the start colour, the cell
        // edge the end colour.
        assert_eq!(g.position(0.5, 0.6), 0.0);
        assert_eq!(g.position(0.0, 0.0), 1.0);

        let clamped = GradientFill::path(2.0, -1.0, 0.5, f64::NAN, vec![stop(0.0), stop(1.0)]);
        assert_eq!(clamped.kind, GradientKind::Path { left: 1.0, right: 0.0, top: 0.5, bottom: 0.5 });
    }
}
