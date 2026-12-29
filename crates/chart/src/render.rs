//! Chart layout: title, legend, axes and every chart kind, drawn into [`Prim`]s.

use std::borrow::Cow;
use std::f32::consts::{PI, TAU};

use gridcraft_model::{
    Chart, ChartGradient, ChartKind, ChartPattern, ChartPictureFill, ChartSurface, ChartTextFormat, LegendPos, LineDash, QuartileMethod, Theme,
    TrendlineKind,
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
mod table;
mod trend;

use cartesian::{cartesian, scatter};
use frame::{Bx, axis_titles, chart_title, on};
pub use kinds::histogram_label_count;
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
    /// The point's own label backdrop, when it sets one.
    pub fill: Option<&'a ChartSurface>,
    /// The point's own label text formatting, when it sets any.
    pub text_format: Option<&'a ChartTextFormat>,
    /// The series label text layer beneath the point's own formatting.
    pub series_text_format: Option<&'a ChartTextFormat>,
    /// Whether a legend-key swatch precedes the text.
    pub legend_key: bool,
}

/// Joins the data-label parts the effective (chart-wide plus point) options enable. `None` means
/// the point deletes its label or every shown part is empty, so nothing is drawn.
pub(crate) fn point_label<'a>(
    chart: &'a Chart,
    series_index: usize,
    index: usize,
    value: f64,
    (source_number_format, series, category, percentage): (&str, &str, Option<&str>, Option<f64>),
) -> Option<PointLabel<'a>> {
    let series_format = chart.format.series.get(&series_index);
    let series_options = series_format.and_then(|style| style.data_labels.as_ref());
    // A block imported from a point-only series `dLbls` still shows the group's content and look:
    // only its point overrides are series-local.
    let options = if series_format.is_some_and(|style| style.data_labels_inherit) {
        chart.format.data_label_options.as_ref()
    } else {
        series_options.or(chart.format.data_label_options.as_ref())
    };
    // A series-local point override wins over the group's entry for that point: deleting point 0
    // in one series must not hide it in another. The group still supplies every other default,
    // including its own point entries for points the series does not mention.
    let point = series_options
        .and_then(|o| u16::try_from(index).ok().and_then(|i| o.points.get(&i)))
        // A point only the group knows (a group-level delete) still applies, so the group map is
        // its own fallback rather than `options`, which is the series block once the series has one.
        .or_else(|| chart.format.data_label_options.as_ref().and_then(|o| u16::try_from(index).ok().and_then(|i| o.points.get(&i))));
    if point.is_some_and(|p| p.delete) {
        return None;
    }
    let (show_value, show_series_name, show_category_name, show_percentage, show_legend_key) = match (options, point) {
        (Some(o), Some(p)) => (
            p.show_value.unwrap_or(o.show_value),
            p.show_series_name.unwrap_or(o.show_series_name),
            p.show_category_name.unwrap_or(o.show_category_name),
            p.show_percentage.unwrap_or(o.show_percentage),
            p.show_legend_key.unwrap_or(o.show_legend_key),
        ),
        (Some(o), None) => (o.show_value, o.show_series_name, o.show_category_name, o.show_percentage, o.show_legend_key),
        // With no chart-group block a point-only series still starts from the value-only
        // defaults and applies its own content overrides on top.
        (None, Some(p)) => (
            p.show_value.unwrap_or(true),
            p.show_series_name.unwrap_or(false),
            p.show_category_name.unwrap_or(false),
            p.show_percentage.unwrap_or(false),
            p.show_legend_key.unwrap_or(false),
        ),
        (None, None) => (true, false, false, false, false),
    };
    // An explicit source link states "use the point's source format" and must beat the group's
    // label override; an omitted numFmt inherits it. Outer `Some` means the scope states a
    // format, inner `None` means the stated format is the source link.
    let point_format = point.and_then(|p| if p.number_format_linked { Some(None) } else { p.number_format.as_deref().map(Some) });
    let series_format = series_options.and_then(|o| if o.number_format_linked { Some(None) } else { o.number_format.as_deref().map(Some) });
    let group_format =
        chart.format.data_label_options.as_ref().and_then(|o| if o.number_format_linked { Some(None) } else { o.number_format.as_deref().map(Some) });
    let number_format = match point_format.or(series_format).or(group_format) {
        Some(Some(code)) => Some(code),
        Some(None) => Some(source_number_format),
        None => None,
    };
    let fmt = Fmt::new(number_format.unwrap_or(source_number_format));
    // A series block states only its own content override: an absent separator or position
    // still inherits the chart-wide group's value rather than falling back to the defaults.
    let group_block = chart.format.data_label_options.as_ref();
    let separator = options.and_then(|o| o.separator.as_deref()).or_else(|| group_block.and_then(|o| o.separator.as_deref())).unwrap_or(", ");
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
    // A key-only label is still drawn: `data_label_point` paints its swatch before the text.
    if text.is_empty() && !show_legend_key {
        return None;
    }
    Some(PointLabel {
        text,
        position: point
            .and_then(|p| p.position.as_deref())
            .or_else(|| options.and_then(|o| o.position.as_deref()))
            .or_else(|| group_block.and_then(|o| o.position.as_deref())),
        fill: point
            .map(|p| &p.fill)
            .filter(|surface| !surface.is_default())
            .or_else(|| series_options.map(|o| &o.fill).filter(|surface| !surface.is_default())),
        text_format: point.map(|p| &p.text).filter(|text| **text != ChartTextFormat::default()),
        series_text_format: series_options.map(|o| &o.text).filter(|text| **text != ChartTextFormat::default()),
        legend_key: show_legend_key,
    })
}

/// Applies a label text format's set properties over `style`, leaving the rest untouched.
fn merge_label_text(style: &mut ChartTextFormat, text: &ChartTextFormat) {
    use gridcraft_model::ChartTextFill;
    style.name = text.name.clone().or_else(|| style.name.clone());
    style.size = text.size.or(style.size);
    // An explicit local fill choice suppresses the inherited competing fills; Automatic keeps
    // merging property by property.
    match text.fill_choice {
        Some(ChartTextFill::None) => {
            // No Fill paints nothing: without a stored colour the renderer must not fall back to
            // a visible default.
            style.color = text.color.or(Some([0, 0, 0, 0]));
            style.gradient = None;
            style.pattern = None;
            style.picture = None;
        }
        Some(ChartTextFill::Solid) => {
            style.color = text.color.or(style.color);
            style.gradient = None;
            style.pattern = None;
            style.picture = None;
        }
        None => {
            style.color = text.color.or(style.color);
            // A local non-solid fill suppresses inherited fills of another kind, in the same
            // picture > pattern > gradient precedence the reader/writer uses.
            if let Some(picture) = &text.picture {
                style.picture = Some(picture.clone());
                style.pattern = None;
                style.gradient = None;
            } else if let Some(pattern) = &text.pattern {
                style.pattern = Some(pattern.clone());
                style.picture = None;
                style.gradient = None;
            } else if let Some(gradient) = &text.gradient {
                style.gradient = Some(gradient.clone());
                style.picture = None;
                style.pattern = None;
            }
        }
    }
    style.bold = text.bold.or(style.bold);
    style.italic = text.italic.or(style.italic);
    style.caps = text.caps.or(style.caps);
    if !text.effects.is_default() {
        style.effects = text.effects.clone();
    }
}

/// Most picture-tile primitives one chart may emit across all its bars/areas/text boxes.
const MAX_CHART_PICTURE_PRIMS: usize = 4096;

struct Ctx<'a> {
    out: Vec<Prim>,
    m: &'a dyn Measure,
    format: &'a gridcraft_model::ChartFormat,
    size: [f32; 2],
    plot: Option<Bx>,
    picture_prims_left: usize,
    /// Index ranges of the primitives a pattern fill emitted. Their colours describe the pattern,
    /// not the series, so the series recolouring pass must leave them alone.
    pattern_ranges: Vec<(usize, usize)>,
    /// Index ranges of the primitives one series emitted, as `(first, one past last, series)`:
    /// what [`Drawing::owners`] is built from, so the UI selects a series by ownership.
    series_ranges: Vec<(usize, usize, usize)>,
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
        let w = self.m.text_width(s, size, bold);
        if w.is_finite() { w.max(0.0) } else { 0.0 }
    }
    /// Width with the text style that will be painted, for titles whose typeface is explicit.
    fn tw_styled(&self, s: &str, size: f32, bold: bool, format: &gridcraft_model::ChartTextFormat) -> f32 {
        let w = self.m.text_width_styled(s, size, bold, format);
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
    /// [`Self::fit`] with the weight of the text that will be painted (`text_role` reads the same
    /// role's `bold` flag), so a bold string is never fitted as if it were regular weight.
    fn fit_weight(&self, s: &str, size: f32, maxw: f32, bold: bool) -> String {
        self.fit_impl(s, size, maxw, |t| self.tw_weight(t, size, bold))
    }
    /// Like [`Self::fit_weight`], using the painted typeface when the text role sets one.
    fn fit_styled(&self, s: &str, size: f32, maxw: f32, bold: bool, format: &gridcraft_model::ChartTextFormat) -> String {
        self.fit_impl(s, size, maxw, |t| self.tw_styled(t, size, bold, format))
    }
    /// The text, size, style and weight a data label will actually paint.
    fn label_paint(&self, label: &PointLabel, fallback_size: f32) -> (String, f32, gridcraft_model::ChartTextFormat, bool) {
        let style = self.label_style(Some(label));
        let size = style.size.unwrap_or(fallback_size);
        let bold = style.bold.unwrap_or(false);
        let text = if style.caps.unwrap_or(false) { label.text.to_uppercase() } else { label.text.clone() };
        (text, size, style, bold)
    }
    /// Width of a label's painted text plus its legend-key swatch when enabled.
    fn label_width(&self, label: &PointLabel, fallback_size: f32) -> f32 {
        let (text, size, style, bold) = self.label_paint(label, fallback_size);
        let swatch = if label.legend_key { (size * 0.85).max(1.0) + 2.0 } else { 0.0 };
        swatch + self.tw_styled(&text, size, bold, &style)
    }
    /// Fits a data label using the size, typeface, weight and capitalization it is painted with,
    /// and reserves room for its legend-key swatch when enabled.
    fn fit_label(&self, label: &PointLabel, fallback_size: f32, maxw: f32) -> String {
        let (text, size, style, bold) = self.label_paint(label, fallback_size);
        let swatch = if label.legend_key { (size * 0.85).max(1.0) + 2.0 } else { 0.0 };
        self.fit_impl(&text, size, (maxw - swatch).max(0.0), |t| self.tw_styled(t, size, bold, &style))
    }
    fn fit_impl(&self, s: &str, _size: f32, maxw: f32, width: impl Fn(&str) -> f32) -> String {
        if width(s) <= maxw {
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
            width(&t) <= maxw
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
        self.text_picture(x, y, &text, size, align, valign, format.picture.as_ref(), &format, format.bold.unwrap_or(false));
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
    /// Draws a resolved point label: first the legend-key swatch when enabled (moving the text
    /// aside to make room), then the label with its per-point backdrop and text style.
    #[allow(clippy::too_many_arguments)]
    fn data_label_point(&mut self, x: f32, y: f32, label: &PointLabel, size: f32, color: Rgba, align: HAlign, valign: VAlign, key: Rgba) {
        let style = self.label_style(Some(label));
        let size = style.size.unwrap_or(size);
        let (x, align) = if label.legend_key {
            let text = if style.caps.unwrap_or(false) { label.text.to_uppercase() } else { label.text.clone() };
            let side = (size * 0.85).max(1.0);
            let gap = 2.0;
            let width = self.tw_styled(&text, size, style.bold.unwrap_or(false), &style);
            let start = match align {
                HAlign::Left => x,
                HAlign::Center => x - (side + gap + width) / 2.0,
                HAlign::Right => x - side - gap - width,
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
    }

    /// The merged text style for data labels: the `data_labels` role, then the chart-wide label
    /// text, then the point's own formatting.
    pub(crate) fn label_style(&self, point: Option<&PointLabel>) -> ChartTextFormat {
        let mut style = self.format.text_style("data_labels");
        if let Some(options) = self.format.data_label_options.as_ref() {
            merge_label_text(&mut style, &options.text);
        }
        if let Some(text) = point.and_then(|label| label.series_text_format) {
            merge_label_text(&mut style, text);
        }
        if let Some(text) = point.and_then(|label| label.text_format) {
            merge_label_text(&mut style, text);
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
        let surface = point
            .and_then(|label| label.fill)
            .or_else(|| self.format.data_label_options.as_ref().map(|o| &o.fill).filter(|surface| !surface.is_default()));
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
            let w = self.tw_styled(&text, size, bold, &style) + 4.0;
            let h = size * 1.3 + 2.0;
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
            self.out.extend(effects::backdrop(&shape, backdrop, &surface.effects));
            let stroke = surface.border.map(|c| (c, surface.border_width.unwrap_or(1.0))).filter(|(_, w)| *w > 0.0);
            let feathered = self.fill_rect_with_effects(
                rect,
                surface.picture.as_ref(),
                surface.pattern.as_ref(),
                surface.gradient.as_ref(),
                fill,
                stroke,
                &shape,
                &surface.effects,
            );
            self.out.extend(if feathered {
                effects::overlay_feathered(&shape, &surface.effects)
            } else {
                effects::overlay(&shape, backdrop, &surface.effects)
            });
        }
        self.text_picture(x, y, &text, size, align, valign, style.picture.as_ref(), &style, bold);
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
    /// Picture tiles bounded by the chart's shared allowance; `None` when the picture cannot be
    /// rendered or its complete tile set does not fit (so the caller falls back to the
    /// pattern/gradient/solid fill). A valid picture that paints nothing returns `Some(empty)`.
    fn picture_prims(&mut self, rect: Bx, picture: &ChartPictureFill, clip: Option<&[[f32; 2]]>) -> Option<Vec<Prim>> {
        let prims = fill::picture_prims(rect, picture, clip)?;
        if prims.is_empty() {
            return Some(Vec::new());
        }
        if prims.len() > self.picture_prims_left {
            return None;
        }
        self.picture_prims_left -= prims.len();
        Some(prims)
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
            && let Some(mut prims) = self.picture_prims(rect, picture, None)
        {
            if let Some(stroke) = stroke {
                prims.push(Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill: None, stroke: Some(stroke), radius: 0.0 });
            }
            self.out.extend(prims);
            return;
        }
        if let Some(p) = pattern.filter(|p| pattern::renderable(p)) {
            let outline =
                stroke.map(|stroke| Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill: None, stroke: Some(stroke), radius: 0.0 });
            self.out.extend(pattern::rect_prims(rect, p, outline.into_iter().collect()));
        } else if let Some(g) = gradient.filter(|g| fill::renderable(g)) {
            let outline =
                stroke.map(|stroke| Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill: None, stroke: Some(stroke), radius: 0.0 });
            self.out.extend(fill::fill_prims(rect, g, outline.into_iter().collect()));
        } else {
            self.out.push(Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill, stroke, radius: 0.0 });
        }
    }
    /// [`Self::fill_rect`], replacing a solid fill with [`effects::feathered_fill`] when the
    /// shape carries a soft edge. Returns whether the fill was feathered, so the caller can skip
    /// the soft-edge overlay it would otherwise add.
    #[allow(clippy::too_many_arguments)]
    fn fill_rect_with_effects(
        &mut self,
        rect: Bx,
        picture: Option<&ChartPictureFill>,
        pattern: Option<&ChartPattern>,
        gradient: Option<&ChartGradient>,
        fill: Option<Rgba>,
        stroke: Option<(Rgba, f32)>,
        shape: &effects::Shape<'_>,
        fx: &gridcraft_model::ChartEffects,
    ) -> bool {
        if picture.is_none()
            && pattern.is_none()
            && gradient.is_none()
            && let Some(color) = fill
            && let Some(prims) = effects::feathered_fill(shape, color, fx)
        {
            self.out.extend(prims);
            if let Some(stroke) = stroke {
                self.out.push(Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill: None, stroke: Some(stroke), radius: 0.0 });
            }
            return true;
        }
        self.fill_rect(rect, picture, pattern, gradient, fill, stroke);
        false
    }
    /// Paints a text role's picture fill behind its text box (the glyphs themselves cannot take a
    /// picture fill, so the image covers the box the text spans).
    #[allow(clippy::too_many_arguments)]
    fn text_picture(
        &mut self,
        x: f32,
        y: f32,
        s: &str,
        size: f32,
        align: HAlign,
        valign: VAlign,
        picture: Option<&ChartPictureFill>,
        format: &gridcraft_model::ChartTextFormat,
        bold: bool,
    ) {
        let Some(picture) = picture else { return };
        let w = self.tw_styled(s, size, bold, format);
        if w <= 0.0 {
            return;
        }
        let h = size * 1.3;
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
        if let Some(prims) = self.picture_prims(Bx { x: x0, y: y0, w, h }, picture, None) {
            self.out.extend(prims);
        }
    }

    /// Paints a text role's picture behind a rotated text box. The image primitive cannot rotate,
    /// so the box is rotated about the anchor first and the picture painted into its bounding box;
    /// for the quarter turns chart titles use that is the same rectangle as the glyph box.
    #[allow(clippy::too_many_arguments)]
    fn text_picture_rotated(
        &mut self,
        x: f32,
        y: f32,
        s: &str,
        size: f32,
        align: HAlign,
        valign: VAlign,
        picture: Option<&ChartPictureFill>,
        rotation: f32,
        format: &gridcraft_model::ChartTextFormat,
        bold: bool,
    ) {
        let Some(picture) = picture else { return };
        if rotation.abs() < 1e-6 {
            return self.text_picture(x, y, s, size, align, valign, Some(picture), format, bold);
        }
        let w = self.tw_styled(s, size, bold, format);
        if w <= 0.0 {
            return;
        }
        let h = size * 1.3;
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
        let (sin, cos) = rotation.sin_cos();
        let corners = [[x0, y0], [x0 + w, y0], [x0 + w, y0 + h], [x0, y0 + h]]
            .map(|p| [x + (p[0] - x) * cos - (p[1] - y) * sin, y + (p[0] - x) * sin + (p[1] - y) * cos]);
        let (minx, maxx, miny, maxy) =
            corners.iter().fold((f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY), |(ax, bx, ay, by), p| {
                (ax.min(p[0]), bx.max(p[0]), ay.min(p[1]), by.max(p[1]))
            });
        if let Some(prims) = self.picture_prims(Bx { x: minx, y: miny, w: maxx - minx, h: maxy - miny }, picture, None) {
            self.out.extend(prims);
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
                point_number_formats: s.point_number_formats.iter().take(MAX_POINTS).cloned().collect(),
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

/// [`render`] with interface strings supplied by the UI.
pub fn render_with_labels(chart: &Chart, data: &ChartData, w: f32, h: f32, m: &dyn Measure, labels: &ChartLabels<'_>) -> Vec<Prim> {
    render_drawing_with_labels(chart, data, w, h, m, labels).prims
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
        picture_prims_left: MAX_CHART_PICTURE_PRIMS,
        pattern_ranges: Vec::new(),
        series_ranges: Vec::new(),
    };
    let area_style = &chart.format.chart_area;
    let border = area_style.border_width.or(chart.format.border_width).unwrap_or(1.0);
    let chart_fill = area_style
        .solid_fill()
        .or_else(|| area_style.pattern.as_ref().and_then(pattern::mid_color))
        .or_else(|| area_style.gradient.as_ref().map(fill::mid_color))
        .unwrap_or(WHITE);
    let chart_shape = effects::Shape::Rect { x: 0.0, y: 0.0, w, h };
    ctx.out.extend(effects::backdrop(&chart_shape, chart_fill, &area_style.effects));
    let feathered = ctx.fill_rect_with_effects(
        Bx { x: 0.0, y: 0.0, w, h },
        area_style.picture.as_ref(),
        area_style.pattern.as_ref(),
        area_style.gradient.as_ref(),
        Some(area_style.fill.unwrap_or(WHITE)),
        (border > 0.0).then_some((area_style.border.unwrap_or(GRID), border)),
        &chart_shape,
        &area_style.effects,
    );
    // Overlays (inner shadow, soft edge) paint over the fill; a feathered fill already emitted its
    // soft-edge bands, so only its inner-shadow overlay remains.
    ctx.out.extend(if feathered {
        effects::overlay_feathered(&chart_shape, &area_style.effects)
    } else {
        effects::overlay(&chart_shape, chart_fill, &area_style.effects)
    });
    let pad = (w.min(h) * 0.04).clamp(2.0, 10.0);
    let mut area = Bx { x: pad, y: pad, w: w - 2.0 * pad, h: h - 2.0 * pad };
    if let Some(t) = chart_title(chart, &data) {
        let size = ctx.font_size("title", TITLE_SIZE.min(h * 0.12)).max(4.0);
        let format = chart.format.text_style("title");
        // `text_role` uppercases what it paints, so fit the transformed string: measuring the
        // original can let the painted title overflow (`ß` alone doubles in width).
        let t = if format.caps.unwrap_or(false) { t.to_uppercase() } else { t };
        let t = ctx.fit_styled(&t, size, area.w, format.bold.unwrap_or(false), &format);
        ctx.text_role("title", w / 2.0, area.y, &t, size, TEXT, HAlign::Center, VAlign::Top);
        let used = size * 1.3 + 4.0;
        area.y += used;
        area.h -= used;
    }
    let entries = legend_entries_with(chart, &data, labels);
    if !entries.is_empty() && area.ok() && !chart.format.legend_overlay {
        area = draw_legend(&mut ctx, &entries, chart.legend, area, chart, data.series.len());
    }
    if area.ok() && !data.series.is_empty() {
        draw_kind(&mut ctx, chart, &data, area);
    }
    if chart.format.legend_overlay && !entries.is_empty() && area.ok() {
        let plot = ctx.plot.unwrap_or(area);
        let start = ctx.out.len();
        draw_legend(&mut ctx, &entries, LegendPos::Right, plot, chart, data.series.len());
        let position = chart.format.legend_position.unwrap_or([plot.right() / w, (plot.y + 4.0) / h]);
        place_group(&mut ctx, start, position, plot);
    }
    owned(ctx, w, h)
}

/// [`finalize`]'s primitives, each traced back to the series that emitted it.
///
/// `finalize` only drops or clamps primitives, never reorders them, so a kept primitive's position
/// in the filtered list identifies its pre-filter index, and that index is inside exactly the
/// series ranges it was drawn between.
fn owned(ctx: Ctx, w: f32, h: f32) -> Drawing {
    let (prims, kept) = finalize_mapped(ctx.out, w, h);
    // The ranges are recorded in paint order and never overlap. Walk them once: rescanning every
    // range for every kept primitive makes a 20,000-category stock chart (40,000 ranges) do
    // hundreds of millions of comparisons. `kept` holds pre-filter indices, so dropped primitives
    // cannot shift the cursor onto the wrong owner.
    let mut ranges = ctx.series_ranges.into_iter();
    let mut next = ranges.next();
    let mut owners = Vec::with_capacity(kept.len());
    for &before in &kept {
        while next.is_some_and(|(_, to, _)| to <= before) {
            next = ranges.next();
        }
        owners.push(next.filter(|(from, to, _)| *from <= before && before < *to).map(|(_, _, series)| series));
    }
    Drawing { prims, owners }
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

fn clamp_stroke(s: Option<(Rgba, f32)>) -> Option<(Rgba, f32)> {
    s.filter(|(_, w)| fin(*w) && *w > 0.0).map(|(c, w)| (c, w.min(50.0)))
}

/// Drops non-finite primitives and clamps every coordinate into the `w`×`h` box.
pub(crate) fn finalize(prims: Vec<Prim>, w: f32, h: f32) -> Vec<Prim> {
    finalize_mapped(prims, w, h).0
}

/// [`finalize`], plus the index each kept primitive had in `prims` (order is preserved).
fn finalize_mapped(prims: Vec<Prim>, w: f32, h: f32) -> (Vec<Prim>, Vec<usize>) {
    let cx = |v: f32| v.clamp(0.0, w);
    let cy = |v: f32| v.clamp(0.0, h);
    let pts_ok = |pts: &[[f32; 2]]| pts.iter().all(|p| fin(p[0]) && fin(p[1]));
    prims
        .into_iter()
        .enumerate()
        .filter_map(|(before, p)| {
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
                    Some(Prim::Line { pts, color, width: width.clamp(0.1, 50.0), dash })
                }
                Prim::Polygon { pts, fill, stroke } => {
                    if !pts_ok(&pts) || pts.len() < 3 {
                        return None;
                    }
                    let pts = pts.into_iter().map(|p| [cx(p[0]), cy(p[1])]).collect();
                    Some(Prim::Polygon { pts, fill, stroke: clamp_stroke(stroke) })
                }
                Prim::Wedge { cx: x, cy: y, r_outer, r_inner, a0, a1, fill, stroke } => {
                    if ![x, y, r_outer, r_inner, a0, a1].iter().all(|v| fin(*v)) {
                        return None;
                    }
                    let (x, y) = (cx(x), cy(y));
                    let maxr = x.min(w - x).min(y).min(h - y);
                    let ro = r_outer.min(maxr);
                    if ro <= 0.0 {
                        return None;
                    }
                    Some(Prim::Wedge { cx: x, cy: y, r_outer: ro, r_inner: r_inner.clamp(0.0, ro), a0, a1, fill, stroke: clamp_stroke(stroke) })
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
                Prim::Image { x, y, w: iw, h: ih, data, mime, alpha, source, clip } => {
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
                        // A mirrored tile has reversed endpoints (`right < left` / `bottom < top`),
                        // which the rasteriser, SVG and print exporters sample back-to-front.
                        (rect[2] != rect[0] && rect[3] != rect[1]).then_some(rect)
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
                            if rect[2] != rect[0] && rect[3] != rect[1] {
                                source = Some(rect);
                            }
                        }
                    }
                    // A clip polygon only ever hides pixels, so a degenerate one is dropped rather
                    // than dropping the picture.
                    let clip = clip.and_then(|pts| {
                        if !pts_ok(&pts) {
                            return None;
                        }
                        let mut pts: Vec<[f32; 2]> = pts.into_iter().map(|p| [cx(p[0]), cy(p[1])]).collect();
                        if pts.first() == pts.last() {
                            pts.pop();
                        }
                        (pts.len() >= 3).then_some(pts)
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
            Prim::Text { x, y, text, size, bold, align, valign, format, .. } => {
                let w = ctx.m.text_width_styled(text, *size, *bold, format.as_ref());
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
            Prim::Rect { x, y, .. } | Prim::Text { x, y, .. } | Prim::Image { x, y, .. } => {
                *x += dx;
                *y += dy;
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
