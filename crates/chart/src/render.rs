//! Chart layout: title, legend, axes and every chart kind, drawn into [`Prim`]s.

use std::borrow::Cow;
use std::f32::consts::{PI, TAU};

use gridcraft_model::{
    Chart, ChartDataLabels, ChartEffects, ChartGradient, ChartKind, ChartPattern, ChartPictureFill, ChartSurface, ChartTextFormat, LegendPos,
    LineDash, QuartileMethod, Theme, TrendlineKind,
};

use crate::axis::{Fmt, Scale, clean, configured_scale, fixed_scale, nice_scale};
use crate::resolve::{MAX_POINTS, MAX_SERIES, MAX_TRENDLINES, points_per_series, series_color};
use crate::trend::{auto_name, fit_trendline, moving_average};
use crate::{ChartData, Drawing, HAlign, Measure, Prim, Rgba, SeriesData, VAlign};

mod cartesian;
mod effects;
mod fill;
mod frame;
mod kinds;
mod legend;
mod lines;
mod pattern;
mod points;
mod rasterfx;
mod table;
mod trend;

use cartesian::{cartesian, scatter};
use frame::{Bx, axis_titles, chart_title, on};
use kinds::{box_whisker, doughnut, funnel, histogram, pareto, pie, radar, stock, treemap, waterfall};
use legend::draw_legend;
pub use legend::{ChartLabels, Swatch, legend_entries, legend_entries_with};
pub use trend::supports_trendline;

pub(crate) const TEXT: Rgba = [0x59, 0x59, 0x59, 0xFF];
const DARK_TEXT: Rgba = [0x26, 0x26, 0x26, 0xFF];
const GRID: Rgba = [0xD9, 0xD9, 0xD9, 0xFF];
const AXIS: Rgba = [0xBF, 0xBF, 0xBF, 0xFF];
const WHITE: Rgba = [0xFF, 0xFF, 0xFF, 0xFF];
const STOCK: Rgba = [0x40, 0x40, 0x40, 0xFF];
pub(crate) const UP: Rgba = [0x3E, 0x9B, 0x5F, 0xFF];
pub(crate) const DOWN: Rgba = [0xD6, 0x4F, 0x45, 0xFF];

const TITLE_SIZE: f32 = 14.0;
const LABEL_SIZE: f32 = 9.0;
const AXIS_TITLE_SIZE: f32 = 10.0;
/// Most categories drawn by category-axis charts.
const MAX_CATS: usize = 20_000;
/// Lines with more points than this are decimated (min/max per pixel column).
pub(crate) const MAX_LINE_PTS: usize = 2000;
/// Most markers per series (after de-duplicating by pixel).
pub(crate) const MAX_MARKERS: usize = 5000;
/// Data labels are skipped when a series has more points than this.
const MAX_LABELS: usize = 200;
/// Columns and bars narrower than this (in pixels) are merged per pixel column into one rectangle.
const MIN_BAR_PX: f32 = 0.25;
/// Most wedges a doughnut draws for the whole chart. The per-series and per-category limits do not
/// bound their product: 255 series of 20,000 categories would be millions of wedges. Every drawable
/// ring shares this budget, so the innermost ring keeps its largest slices and the outer rings are
/// capped instead of the chart dropping rings wholesale.
pub(crate) const MAX_WEDGES: usize = 2_048;
/// Largest divisor a display unit may use, keeping the scaled labels finite.
const MAX_DISPLAY_UNIT: f64 = 1e300;

/// Excel's name for a built-in display unit divisor, shown as the axis' unit label.
pub(crate) fn display_unit_name(divisor: f64) -> Option<&'static str> {
    if !divisor.is_finite() || divisor <= 0.0 || divisor > MAX_DISPLAY_UNIT {
        return None;
    }
    let close = |expected: f64| (divisor / expected - 1.0).abs() < 1e-9;
    if close(100.0) {
        Some("Hundreds")
    } else if close(1_000.0) {
        Some("Thousands")
    } else if close(10_000.0) {
        Some("Ten Thousands")
    } else if close(100_000.0) {
        Some("Hundred Thousands")
    } else if close(1_000_000.0) {
        Some("Millions")
    } else if close(10_000_000.0) {
        Some("Ten Millions")
    } else if close(100_000_000.0) {
        Some("Hundred Millions")
    } else if close(1_000_000_000.0) {
        Some("Billions")
    } else if close(1_000_000_000_000.0) {
        Some("Trillions")
    } else {
        None
    }
}

/// A data label resolved for one point: the chart-wide [`ChartDataLabels`](gridcraft_model::ChartDataLabels)
/// with that point's overrides applied. Absent point flags keep the chart-wide setting, so a map
/// without an entry for the point reproduces the previous text, position and styling exactly.
pub(crate) struct PointLabel<'a> {
    pub text: String,
    /// Effective DrawingML position, point override else chart-wide.
    pub position: Option<&'a str>,
    /// The point's own label backdrop, when it sets one, merged over the group-point one.
    pub fill: Option<ChartSurface>,
    /// The point's own label text formatting, merged over the group-point one.
    pub text_format: Option<ChartTextFormat>,
    /// Whether a legend-key swatch precedes the text.
    pub legend_key: bool,
}

/// The label backdrop a point draws: the point's own surface merged over the chart-wide label
/// surface, so a point that only adds an effect keeps the inherited fill and border. A point's
/// fill family replaces the inherited one as a whole; effects merge property by property.
fn merge_effects(base: &ChartEffects, over: &ChartEffects) -> ChartEffects {
    ChartEffects {
        blur: over.blur.clone().or_else(|| base.blur.clone()),
        outer_shadow: over.outer_shadow.clone().or_else(|| base.outer_shadow.clone()),
        inner_shadow: over.inner_shadow.clone().or_else(|| base.inner_shadow.clone()),
        glow: over.glow.clone().or_else(|| base.glow.clone()),
        soft_edge: over.soft_edge.clone().or_else(|| base.soft_edge.clone()),
        reflection: over.reflection.clone().or_else(|| base.reflection.clone()),
    }
}

/// Merges `over`'s explicit surface properties over `base` field by field.
fn merge_surface(base: &ChartSurface, over: &ChartSurface) -> ChartSurface {
    let mut merged = base.clone();
    if over.fill.is_some() || over.gradient.is_some() || over.pattern.is_some() || over.picture.is_some() {
        merged.fill = over.fill;
        merged.gradient = over.gradient.clone();
        merged.pattern = over.pattern.clone();
        merged.picture = over.picture.clone();
    }
    if over.border.is_some() {
        merged.border = over.border;
    }
    if over.border_width.is_some() {
        merged.border_width = over.border_width;
    }
    merged.effects = if over.effects_explicit { over.effects.clone() } else { merge_effects(&base.effects, &over.effects) };
    merged.effects_explicit = over.effects_explicit || base.effects_explicit;
    merged
}

fn label_surface(point: Option<&PointLabel>, options: Option<&ChartDataLabels>) -> Option<ChartSurface> {
    let inherited = options.map(|o| &o.fill).filter(|surface| !surface.is_default());
    let own = point.and_then(|label| label.fill.as_ref());
    match (inherited, own) {
        (None, None) => None,
        (Some(base), None) => Some(base.clone()),
        (None, Some(own)) => Some(own.clone()),
        (Some(base), Some(own)) => Some(merge_surface(base, own)),
    }
}

/// Joins the data-label parts the effective (chart-wide plus point) options enable. `None` means
/// the point deletes its label or every shown part is empty, so nothing is drawn.
#[allow(clippy::too_many_arguments)]
pub(crate) fn point_label<'a>(
    chart: &'a Chart,
    series_index: usize,
    index: usize,
    value: f64,
    series_number_format: &str,
    series: &str,
    category: Option<&str>,
    percentage: Option<f64>,
) -> Option<PointLabel<'a>> {
    let options = chart.format.data_label_options.as_ref();
    let point_index = u32::try_from(index).ok();
    let group = options.and_then(|o| point_index.and_then(|i| o.points.get(&i)));
    let local = point_index.and_then(|i| chart.format.series.get(&series_index).and_then(|s| s.label_points.get(&i)));
    // A series-scoped `c:dLbl` applies to its own series only: a delete entry on one series
    // must not hide another series' label. Within the series it is more specific than the
    // chart-wide point entry.
    let deleted = local.and_then(|point| point.delete).or_else(|| group.and_then(|point| point.delete)).unwrap_or(false);
    if deleted {
        return None;
    }
    let show_value =
        local.and_then(|p| p.show_value).or_else(|| group.and_then(|p| p.show_value)).unwrap_or_else(|| options.is_none_or(|o| o.show_value));
    let show_series_name = local
        .and_then(|p| p.show_series_name)
        .or_else(|| group.and_then(|p| p.show_series_name))
        .unwrap_or_else(|| options.is_some_and(|o| o.show_series_name));
    let show_category_name = local
        .and_then(|p| p.show_category_name)
        .or_else(|| group.and_then(|p| p.show_category_name))
        .unwrap_or_else(|| options.is_some_and(|o| o.show_category_name));
    let show_percentage = local
        .and_then(|p| p.show_percentage)
        .or_else(|| group.and_then(|p| p.show_percentage))
        .unwrap_or_else(|| options.is_some_and(|o| o.show_percentage));
    let show_legend_key = local
        .and_then(|p| p.show_legend_key)
        .or_else(|| group.and_then(|p| p.show_legend_key))
        .unwrap_or_else(|| options.is_some_and(|o| o.show_legend_key));
    // An explicit source link on the point overrides the chart-group format with the series'
    // own format; an explicit point format wins over both.
    let local_states_format = local.is_some_and(|p| p.number_format.is_some() || p.number_format_linked);
    let source = if local_states_format { local } else { group };
    let number_format = if source.is_some_and(|p| p.number_format_linked) {
        None
    } else {
        source.and_then(|p| p.number_format.as_deref()).or_else(|| options.and_then(|o| o.number_format.as_deref()))
    };
    let fmt = Fmt::new(number_format.unwrap_or(series_number_format));
    let separator = options.and_then(|o| o.separator.as_deref()).unwrap_or(", ");
    let mut parts: Vec<String> = Vec::new();
    if show_value {
        parts.push(fmt.format(value, None));
    }
    if show_series_name && !series.is_empty() {
        parts.push(series.to_string());
    }
    if show_category_name && let Some(category) = category.filter(|c| !c.is_empty()) {
        parts.push(category.to_string());
    }
    if show_percentage && let Some(percentage) = percentage.filter(|p| p.is_finite()) {
        let code = number_format.filter(|code| code.contains('%')).unwrap_or("0.0%");
        parts.push(Fmt::new(code).format(percentage, None));
    }
    let text = parts.join(separator);
    if text.is_empty() && !show_legend_key {
        return None;
    }
    let group_fill = group.map(|p| &p.fill).filter(|surface| !surface.is_default());
    let local_fill = local.map(|p| &p.fill).filter(|surface| !surface.is_default());
    let fill = match (group_fill, local_fill) {
        (None, None) => None,
        (Some(group), None) => Some(group.clone()),
        (None, Some(local)) => Some(local.clone()),
        (Some(group), Some(local)) => Some(merge_surface(group, local)),
    };
    let group_text = group.map(|p| &p.text).filter(|text| **text != ChartTextFormat::default());
    let local_text = local.map(|p| &p.text).filter(|text| **text != ChartTextFormat::default());
    let text_format = match (group_text, local_text) {
        (None, None) => None,
        (Some(group), None) => Some(group.clone()),
        (None, Some(local)) => Some(local.clone()),
        (Some(group), Some(local)) => {
            let mut merged = group.clone();
            merged.merge_label_overlay(local);
            if !local.effects_explicit {
                merged.effects = merge_effects(&group.effects, &local.effects);
            }
            Some(merged)
        }
    };
    Some(PointLabel {
        text,
        position: local
            .and_then(|p| p.position.as_deref())
            .or_else(|| group.and_then(|p| p.position.as_deref()))
            .or_else(|| options.and_then(|o| o.position.as_deref())),
        fill,
        text_format,
        legend_key: show_legend_key,
    })
}

struct Ctx<'a> {
    out: Vec<Prim>,
    m: &'a dyn Measure,
    format: &'a gridcraft_model::ChartFormat,
    size: [f32; 2],
    plot: Option<Bx>,
    /// Index ranges of the primitives a pattern fill emitted. Their colours describe the pattern,
    /// not the series, so the series recolouring pass must leave them alone.
    pattern_ranges: Vec<(usize, usize)>,
    /// Index ranges of the primitives one series emitted, as `(first, one past last, series)`:
    /// what [`Drawing::owners`] is built from, so the UI selects a series by ownership.
    series_ranges: Vec<(usize, usize, usize)>,
    /// Index ranges of one filled datum's picture tiles, as `(first, one past last)`: selection
    /// merges tiles within one datum instead of comparing every tile in the chart.
    tile_groups: Vec<(usize, usize)>,
    /// Index ranges of the primitives the legend emitted (swatches and text).
    legend_ranges: Vec<(usize, usize)>,
    /// Index ranges of one data label (legend key and text).
    label_ranges: Vec<(usize, usize)>,
    /// Convolution work left for this drawing's raster shape effects; past it effects keep their
    /// cheaper vector approximation or crisp fill.
    raster: rasterfx::Budget,
    /// Picture tiles left for this drawing across all fills.
    image_tiles: usize,
    /// Motif primitives left for this drawing's pattern fills; once exhausted fills keep their
    /// pattern background.
    pattern_left: usize,
}

#[cfg(test)]
#[path = "render_perf_tests.rs"]
mod perf_tests;

impl Ctx<'_> {
    fn tw(&self, s: &str, size: f32) -> f32 {
        self.tw_weight(s, size, false)
    }
    /// Width of `s` at `size` in the given weight; the label backdrop must use the same weight as
    /// the text primitive so a bold label is never wider than its background.
    fn tw_weight(&self, s: &str, size: f32, bold: bool) -> f32 {
        self.tw_weight_font(s, size, bold, None)
    }
    fn tw_weight_font(&self, s: &str, size: f32, bold: bool, family: Option<&str>) -> f32 {
        let w = self.m.text_width_font(s, size, bold, family);
        if w.is_finite() { w.max(0.0) } else { 0.0 }
    }
    /// `s` shortened with an ellipsis to fit `maxw`; empty when not even one character fits.
    ///
    /// Binary search over the number of kept characters (at most 400 are tried), about nine
    /// `Measure` calls instead of one per character. It assumes the width of `prefix + "…"` does not
    /// shrink as the prefix grows, which holds for per-character advance sums (`ApproxMeasure`, the
    /// PDF metrics) and for the UI's text layout up to kerning of a few hundredths of a point; with
    /// such a non-monotone measure the result may differ from the old linear scan by a character.
    /// A label with a line break is not monotone (the ellipsis moves to a new line and the widest
    /// line can get shorter), so it takes the linear scan, longest prefix first.
    fn fit(&self, s: &str, size: f32, maxw: f32) -> String {
        self.fit_weight(s, size, maxw, false)
    }
    /// [`fit`], measuring each candidate at `bold` weight for text drawn bold.
    fn fit_weight(&self, s: &str, size: f32, maxw: f32, bold: bool) -> String {
        self.fit_weight_font(s, size, maxw, bold, None)
    }
    fn fit_weight_font(&self, s: &str, size: f32, maxw: f32, bold: bool, family: Option<&str>) -> String {
        if self.tw_weight_font(s, size, bold, family) <= maxw {
            return s.to_string();
        }
        // Byte offset where each of the first 400 characters starts; a prefix of `k` characters
        // (k < number of characters, so the offset exists) ends at `starts[k]`.
        let starts: Vec<usize> = s.char_indices().map(|(i, _)| i).take(400).collect();
        let top = starts.len().saturating_sub(1);
        let fits = |k: usize| -> bool {
            let end = starts.get(k).copied().unwrap_or(s.len());
            let mut t = String::with_capacity(end + 3);
            t.push_str(s.get(..end).unwrap_or(""));
            t.push('…');
            self.tw_weight_font(&t, size, bold, family) <= maxw
        };
        if s.contains('\n') {
            let k = (1..=top).rev().find(|&k| fits(k));
            return k.map_or_else(String::new, |k| format!("{}…", s.get(..starts.get(k).copied().unwrap_or(s.len())).unwrap_or("")));
        }
        let (mut lo, mut hi) = (0usize, top);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if fits(mid) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        if lo == 0 { String::new() } else { format!("{}…", s.get(..starts.get(lo).copied().unwrap_or(s.len())).unwrap_or("")) }
    }
    fn text(&mut self, x: f32, y: f32, s: &str, size: f32, color: Rgba, (align, valign): (HAlign, VAlign)) {
        if s.is_empty() {
            return;
        }
        self.text_role("data_labels", x, y, s, size, color, align, valign);
    }
    fn font_size(&self, role: &str, default: f32) -> f32 {
        self.format.text_style(role).size.unwrap_or(default)
    }
    #[allow(clippy::too_many_arguments)]
    fn text_role(&mut self, role: &str, x: f32, y: f32, s: &str, size: f32, color: Rgba, align: HAlign, valign: VAlign) {
        if s.is_empty() {
            return;
        }
        let format = self.format.text_style(role);
        let text = if format.caps.unwrap_or(false) { s.to_uppercase() } else { s.to_string() };
        let size = format.size.unwrap_or(size);
        self.text_picture(x, y, &text, size, align, valign, format.picture.as_ref(), format.bold.unwrap_or(false));
        self.text_prim(Prim::Text {
            x,
            y,
            text,
            size,
            color: format.color.unwrap_or(color),
            bold: format.bold.unwrap_or(false),
            align,
            valign,
            rotation: 0.0,
            role: role.into(),
            format: Box::new(format),
        });
    }
    /// Pushes a text primitive with its modelled effects (shadow and glow copies) behind it. With
    /// no effects this is exactly one primitive, unchanged.
    fn text_prim(&mut self, text: Prim) {
        self.out.extend(effects::text_effects(&text));
        self.out.push(text);
    }
    /// Draws a data label: the fill behind it from the label options, then its text in the merged
    /// label style. Without options this is exactly the previous value-only text primitive.
    #[allow(clippy::too_many_arguments)]
    fn data_label(&mut self, x: f32, y: f32, s: &str, size: f32, color: Rgba, align: HAlign, valign: VAlign) {
        let start = self.out.len();
        self.data_label_over(x, y, s, size, color, align, valign, None);
        if self.out.len() > start {
            self.label_ranges.push((start, self.out.len()));
        }
    }

    /// Draws a resolved point label: first the legend-key swatch when enabled (moving the text
    /// aside to make room), then the label with its per-point backdrop and text style.
    #[allow(clippy::too_many_arguments)]
    fn data_label_point(&mut self, x: f32, y: f32, label: &PointLabel, size: f32, color: Rgba, align: HAlign, valign: VAlign, key: Rgba) {
        let label_start = self.out.len();
        let style = self.label_style(Some(label));
        let size = style.size.unwrap_or(size);
        let bold = style.bold.unwrap_or(false);
        let (x, align) = if label.legend_key {
            let text = if style.caps.unwrap_or(false) { label.text.to_uppercase() } else { label.text.clone() };
            let side = (size * 0.85).max(1.0);
            let gap = 2.0;
            let text_w = self.tw_weight_font(&text, size, bold, style.name.as_deref());
            let start = match align {
                HAlign::Left => x,
                HAlign::Center => x - (side + gap + text_w) / 2.0,
                HAlign::Right => x - side - gap - text_w,
            };
            let cy = match valign {
                VAlign::Top => y + size / 2.0,
                VAlign::Middle => y,
                VAlign::Bottom => y - size / 2.0,
            };
            self.rect(start, cy - side / 2.0, side, side, key, None);
            (start + side + gap, HAlign::Left)
        } else {
            (x, align)
        };
        self.data_label_over(x, y, &label.text, size, color, align, valign, Some(label));
        if self.out.len() > label_start {
            self.label_ranges.push((label_start, self.out.len()));
        }
    }

    /// The merged text style for data labels: the `data_labels` role, then the chart-wide label
    /// text, then the point's own formatting.
    fn label_style(&self, point: Option<&PointLabel>) -> ChartTextFormat {
        let mut style = self.format.data_label_style();
        if let Some(text) = point.and_then(|label| label.text_format.as_ref()) {
            style.merge_label_overlay(text);
        }
        style
    }

    #[allow(clippy::too_many_arguments)]
    fn data_label_over(&mut self, x: f32, y: f32, s: &str, size: f32, color: Rgba, align: HAlign, valign: VAlign, point: Option<&PointLabel>) {
        if s.is_empty() {
            return;
        }
        let style = self.label_style(point);
        let text = if style.caps.unwrap_or(false) { s.to_uppercase() } else { s.to_string() };
        let size = style.size.unwrap_or(size);
        let bold = style.bold.unwrap_or(false);
        // A point's label surface is merged over the chart-wide label surface field by field, so a
        // point that only adds an effect keeps the inherited backdrop and border.
        let merged_surface = label_surface(point, self.format.data_label_options.as_ref());
        let surface = merged_surface.as_ref();
        // An explicit text colour wins; otherwise an opaque label fill decides the readable colour
        // instead of the caller's default (an outside label's grey would vanish on a grey fill).
        let color = style.color.unwrap_or_else(|| {
            surface
                .and_then(|surface| {
                    surface
                        .solid_fill()
                        .or_else(|| surface.pattern.as_ref().and_then(pattern::mid_color))
                        .or_else(|| surface.gradient.as_ref().map(fill::mid_color))
                })
                .filter(|fill| fill[3] == 255)
                .map(on)
                .unwrap_or(color)
        });
        if let Some(surface) = surface {
            let w = self.tw_weight_font(&text, size, bold, style.name.as_deref()) + 4.0;
            let h = size * 1.3 * text.lines().count().max(1) as f32 + 2.0;
            let x0 = x - match align {
                HAlign::Left => 0.0,
                HAlign::Center => w / 2.0,
                HAlign::Right => w,
            };
            let y0 = y - match valign {
                VAlign::Top => 0.0,
                VAlign::Middle => h / 2.0,
                VAlign::Bottom => h,
            };
            let rect = Bx { x: x0, y: y0, w, h };
            let fill = surface.fill;
            let shape = effects::Shape::Rect { x: x0, y: y0, w, h };
            let backdrop = surface
                .solid_fill()
                .or_else(|| surface.pattern.as_ref().and_then(pattern::mid_color))
                .or_else(|| surface.gradient.as_ref().map(fill::mid_color))
                .unwrap_or([0, 0, 0, 0]);
            self.out.extend(effects::backdrop(&shape, backdrop, &surface.effects, &mut self.raster, false));
            let stroke = surface.border.map(|c| (c, surface.border_width.unwrap_or(1.0))).filter(|(_, w)| *w > 0.0);
            let filter_applies = surface.picture.is_none() && surface.pattern.is_none() && surface.gradient.is_none();
            let mut soft_edge_applied = false;
            let filtered = filter_applies
                .then(|| {
                    effects::filtered_fill(
                        &shape,
                        surface.solid_fill().unwrap_or(backdrop),
                        &surface.effects,
                        &mut self.raster,
                        &mut soft_edge_applied,
                    )
                })
                .flatten();
            let fill_filter = if !filter_applies {
                effects::FillFilter::Skipped
            } else if soft_edge_applied {
                effects::FillFilter::Rasterised { soft_edge: true }
            } else if filtered.is_some() {
                effects::FillFilter::Rasterised { soft_edge: false }
            } else {
                effects::FillFilter::Unavailable
            };
            if let Some(prim) = filtered {
                self.out.push(prim);
                if let Some((color, width)) = stroke {
                    self.out.push(Prim::Rect { x: x0, y: y0, w, h, fill: None, stroke: Some((color, width)), radius: 0.0 });
                }
            } else {
                self.fill_rect(rect, surface.picture.as_ref(), surface.pattern.as_ref(), surface.gradient.as_ref(), fill, stroke);
            }
            self.out.extend(effects::overlay(&shape, backdrop, &surface.effects, &mut self.raster, fill_filter));
        }
        self.text_picture(x, y, &text, size, align, valign, style.picture.as_ref(), style.bold.unwrap_or(false));
        self.text_prim(Prim::Text {
            x,
            y,
            text,
            size,
            color,
            bold: style.bold.unwrap_or(false),
            align,
            valign,
            rotation: 0.0,
            role: "data_labels".into(),
            format: Box::new(style),
        });
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, fill: Rgba, stroke: Option<(Rgba, f32)>) {
        self.out.push(Prim::Rect { x, y, w, h, fill: Some(fill), stroke, radius: 0.0 });
    }
    /// A filled rectangle: the picture, else the pattern's motifs, else the gradient's bands,
    /// else the solid fill (which may be transparent). The border is drawn over the fill. An
    /// unrenderable picture falls through, so an empty blob keeps the solid fill.
    #[allow(clippy::too_many_arguments)]
    fn fill_rect(
        &mut self,
        rect: Bx,
        picture: Option<&ChartPictureFill>,
        pattern: Option<&ChartPattern>,
        gradient: Option<&ChartGradient>,
        fill: Option<Rgba>,
        stroke: Option<(Rgba, f32)>,
    ) {
        if let Some(picture) = picture
            && let Some(prims) = fill::picture_prims(rect, picture, None, &mut self.image_tiles)
        {
            // An empty result is a valid picture fill that paints nothing (zero tile scale);
            // only `None` means the picture is invalid and falls through to the solid fill.
            self.extend_tiles(prims);
            if let Some(stroke) = stroke {
                self.out.push(Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill: None, stroke: Some(stroke), radius: 0.0 });
            }
            return;
        }
        if let Some(p) = pattern.filter(|p| pattern::renderable(p)) {
            let outline =
                stroke.map(|stroke| Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill: None, stroke: Some(stroke), radius: 0.0 });
            self.out.extend(pattern::rect_prims(rect, p, outline.into_iter().collect(), &mut self.pattern_left));
        } else if let Some(g) = gradient.filter(|g| fill::renderable(g)) {
            let outline =
                stroke.map(|stroke| Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill: None, stroke: Some(stroke), radius: 0.0 });
            self.out.extend(fill::fill_prims(rect, g, outline.into_iter().collect()));
        } else {
            self.out.push(Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill, stroke, radius: 0.0 });
        }
    }
    /// Paints a text role's picture fill behind its text box (the glyphs themselves cannot take a
    /// picture fill, so the image covers the box the text spans).
    #[allow(clippy::too_many_arguments)]
    fn text_picture(&mut self, x: f32, y: f32, s: &str, size: f32, align: HAlign, valign: VAlign, picture: Option<&ChartPictureFill>, bold: bool) {
        let Some(picture) = picture else { return };
        let w = self.tw_weight(s, size, bold);
        if w <= 0.0 {
            return;
        }
        let h = size * 1.3 * s.lines().count().max(1) as f32;
        let x0 = x - match align {
            HAlign::Left => 0.0,
            HAlign::Center => w / 2.0,
            HAlign::Right => w,
        };
        let y0 = y - match valign {
            VAlign::Top => 0.0,
            VAlign::Middle => h / 2.0,
            VAlign::Bottom => h,
        };
        let tiles = fill::picture_prims(Bx { x: x0, y: y0, w, h }, picture, None, &mut self.image_tiles).unwrap_or_default();
        self.extend_tiles(tiles);
    }
    /// Paints a picture fill into the vertical box a rotated (y-axis) title occupies. The image
    /// primitive is axis-aligned, but the box follows the title's height instead of extending
    /// horizontally into the plot.
    fn text_picture_vertical(&mut self, x: f32, y: f32, s: &str, size: f32, picture: Option<&ChartPictureFill>, bold: bool) {
        let Some(picture) = picture else { return };
        let length = self.tw_weight(s, size, bold);
        if length <= 0.0 {
            return;
        }
        let thickness = size * 1.3;
        let tiles =
            fill::picture_prims(Bx { x: x - thickness / 2.0, y: y - length / 2.0, w: thickness, h: length }, picture, None, &mut self.image_tiles)
                .unwrap_or_default();
        self.extend_tiles(tiles);
    }
    /// Appends one filled datum's picture tiles and records their range, so selection treats
    /// them as that datum's box without comparing them with other datums' tiles.
    pub(crate) fn extend_tiles(&mut self, prims: Vec<Prim>) {
        let from = self.out.len();
        self.out.extend(prims);
        if self.out.len() > from {
            self.tile_groups.push((from, self.out.len()));
        }
    }
    fn line(&mut self, pts: Vec<[f32; 2]>, color: Rgba, width: f32) {
        if pts.len() >= 2 && width > 0.0 {
            self.out.push(Prim::Line { pts, color, width, dash: false });
        }
    }
    /// Records that the primitives pushed since `from` are series `index`'s own geometry, so
    /// selection can attribute them to it instead of matching colours (see [`Drawing::owners`]).
    pub(crate) fn mark_series(&mut self, from: usize, index: usize) {
        if self.out.len() > from {
            self.series_ranges.push((from, self.out.len(), index));
        }
    }
    fn hline(&mut self, x0: f32, x1: f32, y: f32, color: Rgba, width: f32) {
        self.line(vec![[x0, y], [x1, y]], color, width);
    }
    fn vline(&mut self, x: f32, y0: f32, y1: f32, color: Rgba, width: f32) {
        self.line(vec![[x, y0], [x, y1]], color, width);
    }
}

fn sanitize_vals(v: &[Option<f64>]) -> Vec<Option<f64>> {
    v.iter().take(MAX_POINTS).map(|x| x.filter(|n| n.is_finite()).map(clean)).collect()
}

pub(crate) fn sanitize(d: &ChartData) -> ChartData {
    ChartData {
        palette: d.palette.iter().take(MAX_POINTS).copied().collect(),
        categories: d.categories.iter().take(MAX_POINTS).cloned().collect(),
        category_levels: d.category_levels.iter().take(3).map(|l| l.iter().take(MAX_POINTS).cloned().collect()).collect(),
        series: d
            .series
            .iter()
            .take(MAX_SERIES)
            .enumerate()
            .map(|(i, s)| SeriesData {
                name: s.name.clone(),
                values: sanitize_vals(&s.values),
                x: s.x.as_deref().map(sanitize_vals),
                sizes: s.sizes.as_deref().map(sanitize_vals),
                color: s.color,
                // `resolve` gives each series the kind it is drawn as (`Chart::series_kind`); a
                // caller's combo kind is drawn as a combo's defaults: a column first, then lines.
                kind: match s.kind {
                    ChartKind::Combo if i == 0 => ChartKind::ColumnClustered,
                    ChartKind::Combo => ChartKind::Line,
                    k => k,
                },
                secondary: s.secondary,
                smooth: s.smooth,
                trendlines: s.trendlines.iter().take(MAX_TRENDLINES).cloned().collect(),
                number_format: s.number_format.clone(),
            })
            .collect(),
    }
}

/// Whether `v` survives `sanitize_vals` unchanged.
fn is_clean(v: &Option<f64>) -> bool {
    v.is_none_or(|n| n.is_finite() && clean(n) == n)
}

/// Whether [`sanitize`] and [`apply_budget`] would change `d`.
fn needs_sanitizing(d: &ChartData) -> bool {
    let cap = points_per_series(d.series.len());
    let long = |n: usize| n > cap;
    let mut trendlines = 0usize;
    d.palette.len() > MAX_POINTS
        || long(d.categories.len())
        || d.category_levels.len() > 3
        || d.category_levels.iter().any(|l| l.len() > MAX_POINTS)
        || d.series.len() > MAX_SERIES
        || d.series.iter().any(|s| {
            trendlines += s.trendlines.len();
            s.kind == ChartKind::Combo
                || long(s.values.len())
                || !s.values.iter().all(is_clean)
                || s.x.as_ref().is_some_and(|x| long(x.len()) || !x.iter().all(is_clean))
                || s.sizes.as_ref().is_some_and(|x| long(x.len()) || !x.iter().all(is_clean))
                || s.trendlines.len() > MAX_TRENDLINES
        })
        || trendlines > MAX_TRENDLINES
}

/// Enforces the chart's budget of points (`MAX_TOTAL_POINTS` = series x points: every series and
/// the category list keep their first `MAX_TOTAL_POINTS / series` points) and of trendlines
/// (`MAX_TRENDLINES` per chart, in series order).
fn apply_budget(mut d: ChartData) -> ChartData {
    let cap = points_per_series(d.series.len());
    d.categories.truncate(cap);
    let mut trendlines = MAX_TRENDLINES;
    for s in &mut d.series {
        s.values.truncate(cap);
        for v in [&mut s.x, &mut s.sizes].into_iter().flatten() {
            v.truncate(cap);
        }
        s.trendlines.truncate(trendlines);
        trendlines = trendlines.saturating_sub(s.trendlines.len());
    }
    d
}

/// The data `render` draws: `d` itself when it is already clean and within budget (the usual
/// case: no copy), else a cleaned, truncated copy.
pub(crate) fn sanitized(d: &ChartData) -> Cow<'_, ChartData> {
    if needs_sanitizing(d) { Cow::Owned(apply_budget(sanitize(d))) } else { Cow::Borrowed(d) }
}

/// Lays out and draws a chart into a `w`×`h` box at the origin. Empty for a degenerate box.
pub fn render(chart: &Chart, data: &ChartData, w: f32, h: f32, m: &dyn Measure) -> Vec<Prim> {
    render_drawing(chart, data, w, h, m).prims
}

/// [`render`], keeping the series that owns each primitive. Selection and hit testing need that
/// ownership: colours alone cannot tell two series drawn in the same colour apart.
pub fn render_drawing(chart: &Chart, data: &ChartData, w: f32, h: f32, m: &dyn Measure) -> Drawing {
    render_drawing_with_labels(chart, data, w, h, m, &ChartLabels::default())
}

/// [`render_drawing`] with interface strings supplied by the UI.
pub fn render_drawing_with_labels(chart: &Chart, data: &ChartData, w: f32, h: f32, m: &dyn Measure, labels: &ChartLabels<'_>) -> Drawing {
    if !(w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 || w > 1e7 || h > 1e7 {
        return Drawing::default();
    }
    let data = sanitized(data);
    let mut ctx = Ctx {
        out: Vec::new(),
        m,
        format: &chart.format,
        size: [w, h],
        plot: None,
        pattern_ranges: Vec::new(),
        series_ranges: Vec::new(),
        tile_groups: Vec::new(),
        label_ranges: Vec::new(),
        legend_ranges: Vec::new(),
        raster: rasterfx::Budget::default(),
        image_tiles: fill::MAX_DRAWING_IMAGE_TILES,
        pattern_left: pattern::MAX_DRAWING_PATTERN_PRIMS,
    };
    let area_style = &chart.format.chart_area;
    let border = area_style.border_width.or(chart.format.border_width).unwrap_or(1.0);
    let chart_fill = area_style
        .solid_fill()
        .or_else(|| area_style.pattern.as_ref().and_then(pattern::mid_color))
        .or_else(|| area_style.gradient.as_ref().map(fill::mid_color))
        .unwrap_or(WHITE);
    let area_shape = effects::Shape::Rect { x: 0.0, y: 0.0, w, h };
    ctx.out.extend(effects::backdrop(&area_shape, chart_fill, &area_style.effects, &mut ctx.raster, false));
    let area_stroke = (border > 0.0).then_some((area_style.border.unwrap_or(GRID), border));
    let area_filter_applies = area_style.picture.is_none() && area_style.pattern.is_none() && area_style.gradient.is_none();
    // A transparent chart area has no fill to filter: rasterising it would emit a transparent
    // image that paints nothing and still spends the export image budget.
    let area_fills = area_filter_applies && chart_fill[3] != 0;
    let mut area_soft_edge_applied = false;
    let filtered = area_fills
        .then(|| effects::filtered_fill(&area_shape, chart_fill, &area_style.effects, &mut ctx.raster, &mut area_soft_edge_applied))
        .flatten();
    let area_fill_filter = if !area_filter_applies {
        effects::FillFilter::Skipped
    } else if !area_fills {
        effects::FillFilter::Unavailable
    } else if area_soft_edge_applied {
        effects::FillFilter::Rasterised { soft_edge: true }
    } else if filtered.is_some() {
        effects::FillFilter::Rasterised { soft_edge: false }
    } else {
        effects::FillFilter::Unavailable
    };
    if let Some(prim) = filtered {
        ctx.out.push(prim);
        if let Some((color, width)) = area_stroke {
            ctx.out.push(Prim::Rect { x: 0.0, y: 0.0, w, h, fill: None, stroke: Some((color, width)), radius: 0.0 });
        }
    } else {
        ctx.fill_rect(
            Bx { x: 0.0, y: 0.0, w, h },
            area_style.picture.as_ref(),
            area_style.pattern.as_ref(),
            area_style.gradient.as_ref(),
            Some(area_style.fill.unwrap_or(WHITE)),
            area_stroke,
        );
    }
    // Inner shadows and the overlay fallback draw over the fill, as plot_surface does.
    ctx.out.extend(effects::overlay(&area_shape, chart_fill, &area_style.effects, &mut ctx.raster, area_fill_filter));
    let pad = (w.min(h) * 0.04).clamp(2.0, 10.0);
    let mut area = Bx { x: pad, y: pad, w: w - 2.0 * pad, h: h - 2.0 * pad };
    if let Some(t) = chart_title(chart, &data) {
        // Fit the title at the exact size text_role will paint it: the four-point minimum applies
        // only to the automatic size, never to a configured smaller title.
        let style = ctx.format.text_style("title");
        let size = style.size.unwrap_or(TITLE_SIZE.min(h * 0.12).max(4.0));
        let t = if style.caps.unwrap_or(false) { t.to_uppercase() } else { t };
        let t = ctx.fit_weight_font(&t, size, area.w, style.bold.unwrap_or(false), style.name.as_deref());
        ctx.text_role("title", w / 2.0, area.y, &t, size, TEXT, HAlign::Center, VAlign::Top);
        let used = size * 1.3 + 4.0;
        area.y += used;
        area.h -= used;
    }
    let entries = legend_entries_with(chart, &data, labels);
    if !entries.is_empty() && area.ok() && !chart.format.legend_overlay {
        let from = ctx.out.len();
        area = draw_legend(&mut ctx, &entries, chart.legend, area, chart, data.series.len());
        if ctx.out.len() > from {
            ctx.legend_ranges.push((from, ctx.out.len()));
        }
    }
    if area.ok() && !data.series.is_empty() {
        draw_kind(&mut ctx, chart, &data, area);
    }
    if chart.format.legend_overlay && !entries.is_empty() && area.ok() {
        // The overlay keeps the chart's legend position (a Top legend stays a horizontal row
        // rather than becoming a right-side column) and only moves where that group sits; the
        // plot keeps its size either way.
        let plot = ctx.plot.unwrap_or(area);
        let start = ctx.out.len();
        draw_legend(&mut ctx, &entries, chart.legend, plot, chart, data.series.len());
        if ctx.out.len() > start {
            ctx.legend_ranges.push((start, ctx.out.len()));
        }
        // Default anchor: the group's configured side of the plot (Top/Left against the top-left,
        // Bottom against the bottom, Right against the right edge).
        let default = match chart.legend {
            LegendPos::Left | LegendPos::Top => [plot.x / w, (plot.y + 4.0) / h],
            LegendPos::Bottom => [plot.x / w, (plot.bottom() - 4.0) / h],
            LegendPos::Right | LegendPos::None => [plot.right() / w, (plot.y + 4.0) / h],
        };
        let position = chart.format.legend_position.unwrap_or(default);
        place_group(&mut ctx, start, position, plot);
    }
    owned(ctx, w, h)
}

/// [`finalize`]'s primitives, each traced back to the series that emitted it.
///
/// `finalize` only drops or clamps primitives, never reorders them, so a kept primitive's position
/// in the filtered list identifies its pre-filter index, and that index is inside exactly the
/// series ranges it was drawn between.
fn owned(mut ctx: Ctx, w: f32, h: f32) -> Drawing {
    let (tile_groups, legend_ranges, label_ranges) =
        (std::mem::take(&mut ctx.tile_groups), std::mem::take(&mut ctx.legend_ranges), std::mem::take(&mut ctx.label_ranges));
    let (prims, kept) = finalize_mapped(ctx.out, w, h);
    let owners = kept
        .iter()
        .map(|&before| ctx.series_ranges.iter().find(|&&(from, to, _)| before >= from && before < to).map(|&(_, _, series)| series))
        .collect();
    // Kept primitives preserve order, so a range `from..to` in the pre-filter list maps to a
    // contiguous kept range; drop ranges whose primitives were all discarded.
    let kept_ranges = |groups: Vec<(usize, usize)>| -> Vec<(usize, usize)> {
        groups
            .into_iter()
            .filter_map(|(from, to)| {
                let start = kept.partition_point(|&before| before < from);
                let end = kept.partition_point(|&before| before < to);
                (end > start).then_some((start, end))
            })
            .collect()
    };
    let tiles = kept_ranges(tile_groups);
    let legend = kept_ranges(legend_ranges);
    let labels = kept_ranges(label_ranges);
    Drawing { prims, owners, tiles, legend, labels }
}

fn draw_kind(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    use ChartKind::*;
    match chart.kind {
        Pie => pie(ctx, chart, data, area, 0.0, false),
        Doughnut => doughnut(ctx, chart, data, area),
        Sunburst => pie(ctx, chart, data, area, 0.2, true),
        Treemap => treemap(ctx, chart, data, area),
        Funnel => funnel(ctx, chart, data, area),
        Radar => radar(ctx, chart, data, area),
        _ => {
            let area = axis_titles(ctx, chart, area);
            if !area.ok() {
                return;
            }
            match chart.kind {
                BarClustered | BarStacked | BarStacked100 => cartesian(ctx, chart, data, area, true),
                Scatter | ScatterLines | Bubble => scatter(ctx, chart, data, area),
                Histogram => histogram(ctx, chart, data, area),
                Pareto => pareto(ctx, chart, data, area),
                Waterfall => waterfall(ctx, chart, data, area),
                BoxWhisker => box_whisker(ctx, chart, data, area),
                Stock => stock(ctx, chart, data, area),
                _ => cartesian(ctx, chart, data, area, false),
            }
        }
    }
}

// ---------------------------------------------------------------- final safety pass

fn fin(v: f32) -> bool {
    v.is_finite()
}

/// The width a stroke keeps: a positive width is kept as configured (capped at 50 points), so a
/// thin outline is not silently widened, while a zero or negative width still draws a hairline.
fn stroke_width(w: f32) -> f32 {
    if fin(w) && w > 0.0 { w.min(50.0) } else { 0.1 }
}

fn clamp_stroke(s: Option<(Rgba, f32)>) -> Option<(Rgba, f32)> {
    s.filter(|(_, w)| fin(*w) && *w > 0.0).map(|(c, w)| (c, stroke_width(w)))
}

/// Clip a polygon to the `w`×`h` canvas (Sutherland–Hodgman against four half-planes).
fn clip_rect(mut poly: Vec<[f32; 2]>, w: f32, h: f32) -> Vec<[f32; 2]> {
    // A polygon already inside keeps its vertex order (callers and hit tests read the outline's
    // original ordering).
    if poly.iter().all(|p| p[0] >= 0.0 && p[0] <= w && p[1] >= 0.0 && p[1] <= h) {
        return poly;
    }
    let edges = [0u8, 1, 2, 3];
    for edge in edges {
        if poly.len() < 3 {
            return Vec::new();
        }
        let inside = |p: [f32; 2]| match edge {
            0 => p[0] >= 0.0,
            1 => p[0] <= w,
            2 => p[1] >= 0.0,
            _ => p[1] <= h,
        };
        let intersect = |a: [f32; 2], b: [f32; 2]| -> [f32; 2] {
            let (den, num) = match edge {
                0 | 1 => (b[0] - a[0], if edge == 0 { -a[0] } else { w - a[0] }),
                2 | 3 => (b[1] - a[1], if edge == 2 { -a[1] } else { h - a[1] }),
                _ => (1.0, 0.0),
            };
            let t = if den.abs() > f32::EPSILON { (num / den).clamp(0.0, 1.0) } else { 0.0 };
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        };
        let mut out = Vec::with_capacity(poly.len() + 1);
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            match (inside(a), inside(b)) {
                (true, true) => out.push(b),
                (true, false) => out.push(intersect(a, b)),
                (false, true) => {
                    out.push(intersect(a, b));
                    out.push(b);
                }
                (false, false) => {}
            }
        }
        poly = out;
    }
    poly
}

/// Drops non-finite primitives and clamps every coordinate into the `w`×`h` box.
pub(crate) fn finalize(prims: Vec<Prim>, w: f32, h: f32) -> Vec<Prim> {
    finalize_mapped(prims, w, h).0
}

/// The visible parts of a polygon contour inside the canvas, as open polyline runs clamped to the
/// original edges: closing the clipped fill along the canvas would stroke edges the shape lacks.
fn clip_stroke_runs(pts: &[[f32; 2]], w: f32, h: f32) -> Vec<Vec<[f32; 2]>> {
    let bounds = Bx { x: 0.0, y: 0.0, w, h };
    let mut runs: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut run: Vec<[f32; 2]> = Vec::new();
    let flush = |runs: &mut Vec<Vec<[f32; 2]>>, run: &mut Vec<[f32; 2]>| {
        if run.len() >= 2 {
            runs.push(std::mem::take(run));
        } else {
            run.clear();
        }
    };
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        match lines::clip_segment(a, b, bounds) {
            Some((sa, sb)) if (sa[0] - sb[0]).abs() + (sa[1] - sb[1]).abs() > 1e-6 => {
                let joins = run.last().is_some_and(|last| (last[0] - sa[0]).abs() <= 1e-4 && (last[1] - sa[1]).abs() <= 1e-4);
                if !joins {
                    flush(&mut runs, &mut run);
                    run.push(sa);
                }
                run.push(sb);
            }
            _ => flush(&mut runs, &mut run),
        }
    }
    flush(&mut runs, &mut run);
    if runs.len() > 1 {
        let joins = runs
            .last()
            .and_then(|last| last.last())
            .zip(runs[0].first())
            .is_some_and(|(a, b)| (a[0] - b[0]).abs() <= 1e-4 && (a[1] - b[1]).abs() <= 1e-4);
        if joins {
            // The contour closes across the start vertex: join the last and first open runs.
            if let Some(mut last) = runs.pop() {
                let first = runs.remove(0);
                last.pop();
                last.extend(first);
                runs.insert(0, last);
            }
        }
    }
    runs
}

/// [`finalize`], plus the index each kept primitive had in `prims` (order is preserved).
fn finalize_mapped(prims: Vec<Prim>, w: f32, h: f32) -> (Vec<Prim>, Vec<usize>) {
    let cx = |v: f32| v.clamp(0.0, w);
    let cy = |v: f32| v.clamp(0.0, h);
    let pts_ok = |pts: &[[f32; 2]]| pts.iter().all(|p| fin(p[0]) && fin(p[1]));
    // A polygon that leaves the canvas has its fill clipped separately from its stroke: clipping
    // the closed outline would add canvas-edge segments the original shape never had, and
    // stroking them draws a false line along the chart boundary.
    let mut tagged: Vec<(Prim, usize)> = Vec::with_capacity(prims.len());
    for (before, p) in prims.into_iter().enumerate() {
        if let Prim::Polygon { pts, fill, stroke } = p {
            let outside = pts.iter().any(|p| p[0] < 0.0 || p[0] > w || p[1] < 0.0 || p[1] > h);
            if outside
                && pts.len() >= 3
                && pts_ok(&pts)
                && let Some((color, width)) = clamp_stroke(stroke)
            {
                let clipped = clip_rect(pts.clone(), w, h);
                if clipped.len() >= 3 {
                    tagged.push((Prim::Polygon { pts: clipped, fill, stroke: None }, before));
                }
                for run in clip_stroke_runs(&pts, w, h) {
                    if run.len() >= 2 {
                        tagged.push((Prim::Line { pts: run, color, width, dash: false }, before));
                    }
                }
                continue;
            }
            tagged.push((Prim::Polygon { pts, fill, stroke }, before));
        } else {
            tagged.push((p, before));
        }
    }
    // Picture tiles share one clip `Arc`; finalizing each tile's copy into a fresh `Arc` would
    // split that identity again and make the print mask cache scan the same polygon per tile.
    // Finalize each input clip once and hand every tile the same output `Arc`.
    let mut clips: std::collections::HashMap<usize, Option<std::sync::Arc<Vec<[f32; 2]>>>> = std::collections::HashMap::new();
    tagged
        .into_iter()
        .filter_map(|(p, before)| {
            match p {
                Prim::Rect { x, y, w: rw, h: rh, fill, stroke, radius } => {
                    if !(fin(x) && fin(y) && fin(rw) && fin(rh)) {
                        return None;
                    }
                    let (x0, x1) = (cx(x.min(x + rw)), cx(x.max(x + rw)));
                    let (y0, y1) = (cy(y.min(y + rh)), cy(y.max(y + rh)));
                    if x1 - x0 <= 0.0 || y1 - y0 <= 0.0 {
                        return None;
                    }
                    let radius = if fin(radius) { radius.clamp(0.0, (x1 - x0).min(y1 - y0) / 2.0) } else { 0.0 };
                    Some(Prim::Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0, fill, stroke: clamp_stroke(stroke), radius })
                }
                Prim::Line { pts, color, width, dash } => {
                    if !pts_ok(&pts) || pts.len() < 2 || !fin(width) {
                        return None;
                    }
                    let pts = pts.into_iter().map(|p| [cx(p[0]), cy(p[1])]).collect();
                    Some(Prim::Line { pts, color, width: stroke_width(width), dash })
                }
                Prim::Polygon { pts, fill, stroke } => {
                    if !pts_ok(&pts) || pts.len() < 3 {
                        return None;
                    }
                    // Clip the actual outline: moving each outside vertex onto the canvas edge
                    // would change the visible slope and cover points outside the original polygon.
                    let pts = clip_rect(pts, w, h);
                    if pts.len() < 3 {
                        return None;
                    }
                    Some(Prim::Polygon { pts, fill, stroke: clamp_stroke(stroke) })
                }
                Prim::Wedge { cx: x, cy: y, r_outer, r_inner, a0, a1, fill, stroke } => {
                    if ![x, y, r_outer, r_inner, a0, a1].iter().all(|v| fin(*v)) {
                        return None;
                    }
                    let maxr = x.min(w - x).min(y).min(h - y);
                    if r_outer > maxr {
                        // Clipping the outline keeps the effect radius instead of shrinking the
                        // whole wedge to fit the canvas.
                        let n = (((a1 - a0).abs() / (std::f32::consts::PI / 36.0)).ceil() as usize).clamp(2, 400);
                        let at = |a: f32, r: f32| [x + r * a.sin(), y - r * a.cos()];
                        let mut pts: Vec<[f32; 2]> = (0..=n).map(|i| at(a0 + (a1 - a0) * i as f32 / n as f32, r_outer)).collect();
                        if r_inner > 0.0 {
                            pts.extend((0..=n).rev().map(|i| at(a0 + (a1 - a0) * i as f32 / n as f32, r_inner)));
                        } else {
                            pts.push([x, y]);
                        }
                        let pts = clip_rect(pts, w, h);
                        return (pts.len() >= 3).then_some((Prim::Polygon { pts, fill, stroke: None }, before));
                    }
                    let (x, y) = (cx(x), cy(y));
                    if r_outer <= 0.0 {
                        return None;
                    }
                    Some(Prim::Wedge { cx: x, cy: y, r_outer, r_inner: r_inner.clamp(0.0, r_outer), a0, a1, fill, stroke: clamp_stroke(stroke) })
                }
                Prim::Circle { cx: x, cy: y, r, fill, stroke } => {
                    if !(fin(x) && fin(y) && fin(r)) {
                        return None;
                    }
                    let (x, y) = (cx(x), cy(y));
                    let r = r.min(x.min(w - x).min(y).min(h - y));
                    if r <= 0.0 {
                        return None;
                    }
                    Some(Prim::Circle { cx: x, cy: y, r, fill, stroke: clamp_stroke(stroke) })
                }
                Prim::Image { x, y, w: iw, h: ih, data, mime, alpha, source, clip, fallback, fallback_clip, decorative } => {
                    if !(fin(x) && fin(y) && fin(iw) && fin(ih)) || data.is_empty() || mime.is_empty() {
                        return None;
                    }
                    let (x0, x1) = (cx(x.min(x + iw)), cx(x.max(x + iw)));
                    let (y0, y1) = (cy(y.min(y + ih)), cy(y.max(y + ih)));
                    if x1 - x0 <= 0.0 || y1 - y0 <= 0.0 {
                        return None;
                    }
                    let mut source = source.and_then(|rect| {
                        if !rect.iter().all(|v| fin(*v)) {
                            return None;
                        }
                        let rect = rect.map(|v| v.clamp(0.0, 1.0));
                        (rect[2] > rect[0] && rect[3] > rect[1]).then_some(rect)
                    });
                    // Clipping trims the destination; the visible part must map to the matching part
                    // of the source instead of stretching the whole picture into the remainder.
                    let (ox0, ox1) = (x.min(x + iw), x.max(x + iw));
                    let (oy0, oy1) = (y.min(y + ih), y.max(y + ih));
                    if ox1 > ox0 && oy1 > oy0 {
                        let base = source.unwrap_or([0.0, 0.0, 1.0, 1.0]);
                        let (fx0, fx1) = ((x0 - ox0) / (ox1 - ox0), (x1 - ox0) / (ox1 - ox0));
                        let (fy0, fy1) = ((y0 - oy0) / (oy1 - oy0), (y1 - oy0) / (oy1 - oy0));
                        if fx0 > 0.0 || fx1 < 1.0 || fy0 > 0.0 || fy1 < 1.0 {
                            let (dw, dh) = (base[2] - base[0], base[3] - base[1]);
                            let rect = [base[0] + dw * fx0, base[1] + dh * fy0, base[0] + dw * fx1, base[1] + dh * fy1].map(|v| v.clamp(0.0, 1.0));
                            if rect[2] > rect[0] && rect[3] > rect[1] {
                                source = Some(rect);
                            }
                        }
                    }
                    // A clip polygon only ever hides pixels, so a degenerate one is dropped rather
                    // than dropping the picture.
                    let clip = clip.and_then(|arc| {
                        let key = std::sync::Arc::as_ptr(&arc) as usize;
                        if let Some(done) = clips.get(&key) {
                            return done.clone();
                        }
                        let done = {
                            let pts = &*arc;
                            if !pts_ok(pts) {
                                None
                            } else {
                                let mut pts: Vec<[f32; 2]> = pts.iter().map(|p| [cx(p[0]), cy(p[1])]).collect();
                                if pts.first() == pts.last() {
                                    pts.pop();
                                }
                                (pts.len() >= 3).then_some(std::sync::Arc::new(pts))
                            }
                        };
                        clips.insert(key, done.clone());
                        done
                    });
                    Some(Prim::Image {
                        x: x0,
                        y: y0,
                        w: x1 - x0,
                        h: y1 - y0,
                        data,
                        mime,
                        alpha: if fin(alpha) { alpha.clamp(0.0, 1.0) } else { 0.0 },
                        source,
                        clip,
                        // A zero-alpha fallback would paint nothing; do not carry it as a solid fill.
                        fallback: fallback.filter(|color| color[3] != 0),
                        fallback_clip,
                        decorative,
                    })
                }
                Prim::Text { x, y, text, size, color, bold, align, valign, rotation, role, format } => {
                    if !(fin(x) && fin(y) && fin(size) && fin(rotation)) || text.is_empty() {
                        return None;
                    }
                    Some(Prim::Text { x: cx(x), y: cy(y), text, size: size.clamp(1.0, 200.0), color, bold, align, valign, rotation, role, format })
                }
            }
            .map(|prim| (prim, before))
        })
        .unzip()
}

/// Places a legend or equation group using an origin normalized to chart dimensions.
/// The origin is clamped using the whole group's bounds, preserving its internal spacing.
fn place_group(ctx: &mut Ctx, start: usize, position: [f32; 2], plot: Bx) {
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    let mut include = |x: f32, y: f32| {
        lo[0] = lo[0].min(x);
        lo[1] = lo[1].min(y);
        hi[0] = hi[0].max(x);
        hi[1] = hi[1].max(y);
    };
    for p in ctx.out.iter().skip(start) {
        match p {
            Prim::Text { x, y, text, size, bold, align, valign, .. } => {
                let w = ctx.m.text_width(text, *size, *bold);
                let h = *size * 1.3;
                let x = *x
                    - match align {
                        HAlign::Left => 0.0,
                        HAlign::Center => w / 2.0,
                        HAlign::Right => w,
                    };
                let y = *y
                    - match valign {
                        VAlign::Top => 0.0,
                        VAlign::Middle => h / 2.0,
                        VAlign::Bottom => h,
                    };
                include(x, y);
                include(x + w, y + h);
            }
            Prim::Rect { x, y, w, h, .. } | Prim::Image { x, y, w, h, .. } => {
                include(*x, *y);
                include(x + w, y + h);
            }
            Prim::Circle { cx, cy, r, .. } => {
                include(cx - r, cy - r);
                include(cx + r, cy + r);
            }
            Prim::Line { pts, .. } | Prim::Polygon { pts, .. } => {
                for p in pts {
                    include(p[0], p[1]);
                }
            }
            Prim::Wedge { cx, cy, r_outer, .. } => {
                include(cx - r_outer, cy - r_outer);
                include(cx + r_outer, cy + r_outer);
            }
        }
    }
    if !lo[0].is_finite() || !position.iter().all(|v| v.is_finite()) {
        return;
    }
    let dx = (position[0] * ctx.size[0]).clamp(plot.x, (plot.right() - (hi[0] - lo[0])).max(plot.x)) - lo[0];
    let dy = (position[1] * ctx.size[1]).clamp(plot.y, (plot.bottom() - (hi[1] - lo[1])).max(plot.y)) - lo[1];
    for p in ctx.out.iter_mut().skip(start) {
        match p {
            Prim::Rect { x, y, .. } | Prim::Text { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Prim::Image { x, y, clip, fallback_clip, .. } => {
                *x += dx;
                *y += dy;
                if let Some(clip) = clip {
                    for point in std::sync::Arc::make_mut(clip) {
                        point[0] += dx;
                        point[1] += dy;
                    }
                }
                if let Some(fallback) = fallback_clip {
                    for point in fallback {
                        point[0] += dx;
                        point[1] += dy;
                    }
                }
            }
            Prim::Circle { cx, cy, .. } | Prim::Wedge { cx, cy, .. } => {
                *cx += dx;
                *cy += dy;
            }
            Prim::Line { pts, .. } | Prim::Polygon { pts, .. } => {
                for p in pts {
                    p[0] += dx;
                    p[1] += dy;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ApproxMeasure;
    use gridcraft_model::Anchor;

    fn chart(kind: ChartKind) -> Chart {
        Chart {
            id: 1,
            kind,
            anchor: Anchor::default(),
            title: Some("Quarterly Sales".into()),
            series: vec![],
            legend: LegendPos::Bottom,
            data_labels: false,
            data_table: None,
            gridlines: true,
            style: 0,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            format: Default::default(),
        }
    }

    fn sample(kind: ChartKind) -> ChartData {
        ChartData {
            categories: vec!["A".into(), "B".into()],
            category_levels: vec![],
            palette: vec![],
            series: vec![SeriesData {
                name: "S".into(),
                values: vec![Some(10.0), Some(20.0)],
                color: [20, 96, 130, 255],
                kind,
                ..Default::default()
            }],
        }
    }

    #[test]
    fn default_histogram_labels_record_their_primitive_range() {
        let c = Chart { data_labels: true, ..chart(ChartKind::Histogram) };
        let data = ChartData {
            categories: vec![],
            category_levels: vec![],
            palette: vec![],
            series: vec![SeriesData {
                name: "S".into(),
                values: vec![Some(1.0), Some(2.0), Some(2.5), Some(3.0)],
                color: [20, 96, 130, 255],
                kind: ChartKind::Histogram,
                ..Default::default()
            }],
        };
        let drawing = render_drawing(&c, &data, 480.0, 320.0, &ApproxMeasure);
        let labels: Vec<usize> = drawing
            .prims
            .iter()
            .enumerate()
            .filter_map(|(i, p)| matches!(p, Prim::Text { role, .. } if role == "data_labels").then_some(i))
            .collect();
        assert!(!labels.is_empty(), "the histogram counts are labelled");
        for i in labels {
            assert!(drawing.is_data_label(i), "default label primitive {i} is inside the recorded range: {:?}", drawing.labels);
        }
    }

    #[test]
    fn a_configured_small_title_is_fitted_at_its_painted_size() {
        let mut c = chart(ChartKind::ColumnClustered);
        let title = "A".repeat(50);
        c.title = Some(title.clone());
        c.format.text.insert("title".into(), ChartTextFormat { size: Some(1.0), ..Default::default() });
        let prims = render(&c, &sample(ChartKind::ColumnClustered), 100.0, 100.0, &ApproxMeasure);
        let Prim::Text { text, size, .. } = prims.iter().find(|p| matches!(p, Prim::Text { role, .. } if role == "title")).expect("title") else {
            panic!("title is text");
        };
        assert_eq!(*size, 1.0, "the configured size is painted");
        assert_eq!(text, &title, "the title fits at one point instead of truncating at four");
    }
}
