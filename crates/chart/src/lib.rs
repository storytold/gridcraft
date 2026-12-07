//! GridCraft charts (layer L3, toolkit-free).
//!
//! - [`resolve`] pulls series names, categories and values out of a workbook,
//! - [`render`] lays a chart out into a list of drawing primitives ([`Prim`]) that any UI
//!   toolkit (or the built-in [`rasterize`]) can paint,
//! - [`render_sparkline`] draws in-cell sparklines,
//! - [`rasterize`] turns primitives into RGBA pixels for PNG export and tests.
//!
//! The look (palette, greys, spacing) is GridCraft's own design.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod axis;
mod raster;
mod render;
mod resolve;
mod sparkline;
mod text;
mod trend;

#[cfg(test)]
mod tests;

pub use gridcraft_model::{Chart, ChartGradient, ChartKind, LegendPos, SparklineKind, Trendline, TrendlineKind};
use serde::{Deserialize, Serialize};
pub use text::rotate_about as rotate_text_point;
pub use text::{ASCENT, LinearTextGradient, baseline_offset, glyph_fill_box};

/// Picture-fill decode limits, shared by every path that paints an embedded picture (the chart
/// rasteriser, the UI texture cache and the PDF export) so a picture one path shows, another can
/// too.
pub const MAX_PICTURE_SIDE: u32 = 16_384;
pub const MAX_PICTURE_PIXELS: u64 = 64_000_000;
pub const MAX_PICTURE_DECODE_BYTES: u64 = 512 * 1024 * 1024;

pub use axis::{Scale, format_number, nice_scale};
pub use raster::rasterize;
pub use render::{ChartLabels, Swatch, legend_entries, legend_entries_with, render, render_drawing, render_drawing_with_labels, supports_trendline};
pub use resolve::{default_palette, has_volatile_series, resolve, series_color};
pub use sparkline::render_sparkline;

/// Straight (non-premultiplied) RGBA colour.
pub type Rgba = [u8; 4];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}

/// How a text primitive's glyphs are filled.
///
/// [`TextFill::Solid`] uses the primitive's `color`; a gradient lays the stops over the text's own
/// box (its measured width by its line height). Only linear gradients render on glyphs: a
/// radial/rect/shape path has no angle to lay over a run, so [`TextFill::from`] keeps the solid
/// colour for it, matching how shape gradients fall back.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum TextFill {
    /// The primitive's `color`.
    #[default]
    Solid,
    /// A linear gradient across the text box. Sanitized when the primitive is built.
    Gradient(Box<ChartGradient>),
}

impl TextFill {
    /// The fill a resolved [`gridcraft_model::ChartTextFormat`] asks for.
    pub fn from_format(format: &gridcraft_model::ChartTextFormat) -> Self {
        // One fill slot: a picture or pattern wins over a gradient, as it does for shapes.
        if format.picture.is_some() || format.pattern.is_some() {
            return Self::Solid;
        }
        match &format.gradient {
            Some(gradient) if LinearTextGradient::renderable(gradient) => Self::Gradient(Box::new(gradient.sanitized().unwrap_or_default())),
            _ => Self::Solid,
        }
    }

    /// The gradient that paints this fill, or `None` for the solid colour.
    pub fn gradient(&self) -> Option<&ChartGradient> {
        match self {
            Self::Solid => None,
            Self::Gradient(gradient) => Some(gradient),
        }
    }

    /// Whether this is a gradient fill.
    pub fn is_gradient(&self) -> bool {
        matches!(self, Self::Gradient(_))
    }
}

/// A drawing primitive in chart coordinates (origin top-left, y down, units = points/pixels).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Prim {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Option<Rgba>,
        stroke: Option<(Rgba, f32)>,
        radius: f32,
    },
    Line {
        pts: Vec<[f32; 2]>,
        color: Rgba,
        width: f32,
        dash: bool,
    },
    Polygon {
        pts: Vec<[f32; 2]>,
        fill: Rgba,
        stroke: Option<(Rgba, f32)>,
    },
    /// Pie/doughnut sector: centre, radii, angles in radians (0 = 12 o'clock, clockwise).
    Wedge {
        cx: f32,
        cy: f32,
        r_outer: f32,
        r_inner: f32,
        a0: f32,
        a1: f32,
        fill: Rgba,
        stroke: Option<(Rgba, f32)>,
    },
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
        fill: Option<Rgba>,
        stroke: Option<(Rgba, f32)>,
    },
    /// A picture fill: encoded image bytes drawn into the `x`/`y`/`w`/`h` box.
    ///
    /// `source` crops the decoded picture, as `[left, top, right, bottom]` fractions of its
    /// width and height (`None` is the whole picture); tiling is laid out as many `Image` prims,
    /// each already clipped to its shape. `alpha` is the opacity in `0.0..=1.0`. `clip` masks the
    /// image to a polygon in chart coordinates (even-odd fill); `None` keeps the whole box.
    Image {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        #[serde(with = "gridcraft_model::b64::shared")]
        data: std::sync::Arc<Vec<u8>>,
        mime: String,
        alpha: f32,
        source: Option<[f32; 4]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<Vec<[f32; 2]>>,
    },
    /// Text anchored at `(x, y)` per `align`/`valign`, rotated by `rotation` radians about the anchor.
    Text {
        /// Element used to select and format the text (title, legend, axes, data labels, trendline).
        #[serde(default)]
        role: String,
        /// Effective text style after inheriting the whole-chart defaults.
        #[serde(default)]
        format: Box<gridcraft_model::ChartTextFormat>,
        x: f32,
        y: f32,
        text: String,
        size: f32,
        /// The solid colour: the fill itself for [`TextFill::Solid`], and the colour effects
        /// (shadow, glow) and hit testing use otherwise.
        color: Rgba,
        /// Glyph fill; defaults to [`TextFill::Solid`] so older drawings keep their colour.
        #[serde(default)]
        fill: TextFill,
        bold: bool,
        align: HAlign,
        valign: VAlign,
        rotation: f32,
    },
}

/// A rendered chart: its primitives and, for each one, the series whose geometry it is.
///
/// Selection needs ownership. Matching a primitive's colour against the series palette confuses two
/// series drawn in the same colour, and a picture-filled bar has no series colour to match at all,
/// so the UI cannot tell what it clicked from the primitives alone. The renderer records the series
/// while it lays each one out; chart furniture (axes, gridlines, the legend, titles) has no owner.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Drawing {
    pub prims: Vec<Prim>,
    /// `owners[i]` is the index into [`crate::ChartData::series`] of the series that drew `prims[i]`.
    pub owners: Vec<Option<usize>>,
}

impl Drawing {
    /// A drawing in which no primitive belongs to a series.
    pub fn unowned(prims: Vec<Prim>) -> Self {
        Self { owners: vec![None; prims.len()], prims }
    }

    /// The series that owns `prims[index]`, if any.
    pub fn owner(&self, index: usize) -> Option<usize> {
        self.owners.get(index).copied().flatten()
    }
}

/// Measures text width (the UI passes real font metrics; tests use a fixed-width approximation).
pub trait Measure {
    fn text_width(&self, text: &str, size: f32, bold: bool) -> f32;
}

/// Fixed-width approximation: `0.55 × size` per character (bold 10% wider).
#[derive(Clone, Copy, Debug, Default)]
pub struct ApproxMeasure;

impl Measure for ApproxMeasure {
    fn text_width(&self, text: &str, size: f32, bold: bool) -> f32 {
        let n = text.chars().count() as f32;
        n * 0.55 * size * if bold { 1.1 } else { 1.0 }
    }
}

/// Resolved data: series names, categories and values pulled from the workbook.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChartData {
    pub categories: Vec<String>,
    /// Outer levels of a multi-level category axis (a category range two columns wide beside a
    /// column of values: year beside month), nearest the labels first. One entry per category,
    /// non-empty where a group starts: `["2023", "", "", "2024", "", ""]`.
    #[serde(default)]
    pub category_levels: Vec<Vec<String>>,
    pub series: Vec<SeriesData>,
    /// Workbook-theme colours for the points of pie-like charts, repeating (point `j` uses entry `j % len`); empty uses the default theme.
    #[serde(default)]
    pub palette: Vec<Rgba>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeriesData {
    pub name: String,
    pub values: Vec<Option<f64>>,
    /// Numeric X values (scatter, bubble).
    pub x: Option<Vec<Option<f64>>>,
    /// Bubble sizes.
    pub sizes: Option<Vec<Option<f64>>>,
    pub color: Rgba,
    /// The kind this series is drawn as. `resolve` sets it from `Chart::series_kind`. `render`
    /// reads it for every series of a vertical cartesian or scatter chart, so a hand-built
    /// `ChartData` sets it too (`SeriesData::default()` gives `ColumnClustered`).
    pub kind: ChartKind,
    /// Plotted against the secondary (right) value axis.
    pub secondary: bool,
    /// Draw line segments as a smoothed (spline) curve.
    pub smooth: bool,
    /// Trendlines to fit and draw over this series.
    pub trendlines: Vec<TrendlineData>,
    /// Number format code of the source values ("General" by default).
    pub number_format: String,
}

/// A trendline to draw: the model settings with the line colour resolved against the theme.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrendlineData {
    pub spec: Trendline,
    pub color: Rgba,
}

impl Default for SeriesData {
    fn default() -> Self {
        SeriesData {
            name: String::new(),
            values: vec![],
            x: None,
            sizes: None,
            color: [0x15, 0x60, 0x82, 0xFF],
            kind: ChartKind::ColumnClustered,
            secondary: false,
            smooth: false,
            trendlines: vec![],
            number_format: "General".into(),
        }
    }
}
