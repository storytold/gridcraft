//! Office 2016 chart types (histogram, box & whisker, waterfall, funnel, treemap, sunburst),
//! which files keep as `cx:chartSpace` "chartex" parts (`xl/charts/chartExN.xml`) rather than
//! DrawingML chart parts.

use std::{collections::HashMap, fmt::Write as _};

use gridcraft_core::RangeRef;
use gridcraft_formula::{Expr, SheetSel};
use gridcraft_model::{Chart, ChartKind, ChartSurface, ChartTextFormat, LegendPos, QuartileMethod, Series, Theme, Workbook};

use crate::drawing::{dml_color, srgb};
use crate::xml::{El, esc, esc_attr};

pub const CT_CHARTEX: &str = "application/vnd.ms-office.chartex+xml";
pub const REL_CHARTEX: &str = "http://schemas.microsoft.com/office/2014/relationships/chartEx";
pub const CT_STYLE: &str = "application/vnd.ms-office.chartstyle+xml";
pub const CT_COLORS: &str = "application/vnd.ms-office.chartcolorstyle+xml";
pub const REL_STYLE: &str = "http://schemas.microsoft.com/office/2011/relationships/chartStyle";
pub const REL_COLORS: &str = "http://schemas.microsoft.com/office/2011/relationships/chartColorStyle";

/// Kinds written as chartex parts.
pub fn is_chartex(k: ChartKind) -> bool {
    use craft_drawingml::chart::ChartType;
    match k {
        ChartKind::Histogram => ChartType::Histogram.is_chartex(),
        ChartKind::Pareto => ChartType::Pareto.is_chartex(),
        ChartKind::BoxWhisker => ChartType::BoxWhisker.is_chartex(),
        ChartKind::Waterfall => ChartType::Waterfall.is_chartex(),
        ChartKind::Funnel => ChartType::Funnel.is_chartex(),
        ChartKind::Treemap => ChartType::Treemap.is_chartex(),
        ChartKind::Sunburst => ChartType::Sunburst.is_chartex(),
        _ => false,
    }
}

/// The `mc:Choice` requirement for a kind's drawing frame: (prefix, namespace). Funnel charts
/// came in a later revision of the format.
pub fn requires(k: ChartKind) -> (&'static str, &'static str) {
    match k {
        ChartKind::Funnel => ("cx2", "http://schemas.microsoft.com/office/drawing/2015/10/21/chartex"),
        _ => ("cx1", "http://schemas.microsoft.com/office/drawing/2015/9/8/chartex"),
    }
}

// ---------------------------------------------------------------- reading

fn chartex_formula(dim: &El) -> Option<String> {
    let f = dim.child("f")?;
    Some(crate::fmla::from_file(&crate::chart::chart_ref_from_file(&f.text)))
}

fn chartex_text(tx: &El) -> Option<String> {
    if let Some(d) = tx.child("txData") {
        if let Some(f) = d.child("f") {
            return Some(crate::chart::chart_ref_from_file(&f.text));
        }
        return d.child("v").map(|v| v.text.clone());
    }
    let rich = tx.child("rich")?;
    let paras: Vec<String> = rich.kids("p").map(|p| p.kids("r").filter_map(|r| r.child("t")).map(|t| t.text.as_str()).collect()).collect();
    let s = paras.join("\n");
    if s.is_empty() { None } else { Some(s) }
}

pub(crate) fn from_dml_chartex(dc: craft_drawingml::chart::Chart, root: Option<&El>, theme: &Theme) -> Option<Chart> {
    use craft_drawingml::chart::ChartType;
    let kind = match dc.kind {
        ChartType::Histogram => ChartKind::Histogram,
        ChartType::Pareto => ChartKind::Pareto,
        ChartType::BoxWhisker => ChartKind::BoxWhisker,
        ChartType::Waterfall => ChartKind::Waterfall,
        ChartType::Funnel => ChartKind::Funnel,
        ChartType::Treemap => ChartKind::Treemap,
        ChartType::Sunburst => ChartKind::Sunburst,
        _ => return None,
    };
    let default_quartiles = if dc.inclusive_quartiles { QuartileMethod::Inclusive } else { QuartileMethod::Exclusive };
    let mut data = HashMap::new();
    if let Some(chart_data) = root.and_then(|r| r.child("chartData")) {
        for d in chart_data.kids("data") {
            // Match the previous first-definition lookup even if an input repeats an ID.
            data.entry(d.attr("id").unwrap_or("")).or_insert_with(|| {
                let cat = d.kids("strDim").chain(d.kids("numDim")).find(|x| matches!(x.attr("type"), Some("cat" | "x"))).and_then(chartex_formula);
                let val = d.kids("numDim").find(|x| matches!(x.attr("type"), Some("val" | "size" | "y"))).and_then(chartex_formula);
                (cat, val)
            });
        }
    }
    // Match craft-drawingml's boolean rule: only true literals hide a series. An explicit
    // hidden="0" is visible and must stay paired with its parsed series by index.
    let hidden_true = |e: &El| matches!(e.attr("hidden").map(str::trim), Some("1" | "true" | "on" | "t"));
    let series_els: Vec<&El> = root
        .and_then(|r| r.path(&["chart", "plotArea", "plotAreaRegion"]))
        .map(|region| region.kids("series").filter(|s| s.attr("layoutId") != Some("paretoLine") && !hidden_true(s)).collect())
        .unwrap_or_default();
    let mut series: Vec<Series> = dc
        .series
        .into_iter()
        .enumerate()
        .map(|(idx, s)| {
            let sel = series_els.get(idx).copied();
            let (cat, val) = sel.and_then(|el| el.child_val("dataId")).and_then(|id| data.get(id)).cloned().unwrap_or_default();
            let color = s
                .fill
                .as_ref()
                .and_then(|f| match f {
                    craft_drawingml::style::Fill::Solid { color } => crate::chart::map_dml_color(color),
                    _ => None,
                })
                .or_else(|| sel.and_then(|el| el.path(&["spPr", "solidFill"])).and_then(crate::drawing::dml_color))
                .filter(|c| *c != gridcraft_model::Color::Theme(4 + (idx % 6) as u8, 0));
            let quartiles = sel
                .and_then(|el| el.path(&["layoutPr", "statistics"]))
                .and_then(|st| st.attr("quartileMethod"))
                .map(|m| if m == "inclusive" { QuartileMethod::Inclusive } else { QuartileMethod::Exclusive })
                .unwrap_or(default_quartiles);
            let name = sel
                .and_then(|el| el.child("tx"))
                .and_then(chartex_text)
                .or_else(|| s.refs.name.as_deref().map(crate::chart::chart_ref_from_file))
                .or_else(|| (!s.name.is_empty()).then_some(s.name));
            let categories = cat.or_else(|| s.refs.categories.as_deref().map(|f| crate::fmla::from_file(&crate::chart::chart_ref_from_file(f))));
            let values =
                val.or_else(|| s.refs.values.as_deref().map(|f| crate::fmla::from_file(&crate::chart::chart_ref_from_file(f)))).unwrap_or_default();
            Series { quartiles, name, categories, values, color, ..Default::default() }
        })
        .collect();
    // Excel hides every Pareto column after the first, and craft's chartex parser drops
    // hidden series. Keep them so the extra value columns survive an xlsx round trip.
    if kind == ChartKind::Pareto
        && let Some(region) = root.and_then(|r| r.path(&["chart", "plotArea", "plotAreaRegion"]))
    {
        for sel in region.kids("series").filter(|s| hidden_true(s) && s.attr("layoutId") != Some("paretoLine")) {
            let (cat, val) = sel.child_val("dataId").and_then(|id| data.get(id)).cloned().unwrap_or_default();
            let idx = series.len();
            let quartiles = sel
                .path(&["layoutPr", "statistics"])
                .and_then(|st| st.attr("quartileMethod"))
                .map(|m| if m == "inclusive" { QuartileMethod::Inclusive } else { QuartileMethod::Exclusive })
                .unwrap_or(default_quartiles);
            let color = sel
                .path(&["spPr", "solidFill"])
                .and_then(crate::drawing::dml_color)
                .filter(|c| *c != gridcraft_model::Color::Theme(4 + (idx % 6) as u8, 0));
            series.push(Series {
                quartiles,
                name: sel.child("tx").and_then(chartex_text),
                categories: cat,
                values: val.unwrap_or_default(),
                color,
                ..Default::default()
            });
        }
    }
    let legend = match dc.legend.as_deref() {
        None => LegendPos::None,
        Some("b") => LegendPos::Bottom,
        Some("t") => LegendPos::Top,
        Some("l") => LegendPos::Left,
        Some(_) => LegendPos::Right,
    };
    let axis_title = |is_val: bool| -> Option<String> {
        let pa = root?.path(&["chart", "plotArea"])?;
        let ax = pa.kids("axis").find(|a| if is_val { a.child("valScaling").is_some() } else { a.child("catScaling").is_some() })?;
        let title = ax.child("title")?;
        if let Some(v) = title.path(&["tx", "txData", "v"]).map(|v| v.text.trim()).filter(|t| !t.is_empty()) {
            return Some(v.to_string());
        }
        let rich = title.path(&["tx", "rich"])?;
        let text: String = rich
            .kids("p")
            .map(|p| p.kids("r").filter_map(|r| r.child("t")).map(|t| t.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        (!text.trim().is_empty()).then_some(text)
    };
    // ChartEx pictures live inline in the extension: it has no picture relationships to resolve.
    let mut format = root.and_then(|root| crate::chart::read_custom_format(root, None)).unwrap_or_default();
    if let Some(root) = root {
        if let Some(legend) = root.path(&["chart", "legend"]) {
            format.legend_overlay = legend.flag("overlay", false);
            crate::chart::merge_native_surface(&mut format.legend, legend.child("spPr"), theme);
        }
        crate::chart::merge_native_surface(&mut format.chart_area, root.child("spPr"), theme);
        if let Some(plot) = root.path(&["chart", "plotArea"]) {
            crate::chart::merge_native_surface(&mut format.plot_area, plot.child("spPr"), theme);
            // ChartEx axis ids are unsigned identifiers, not role codes: pick the axes by their
            // scaling element, as the title reader above does, and fall back to GridCraft's own
            // ids 0 and 1 only when a role has no scaling child.
            let role_axis = |val: bool| {
                let scaling = if val { "valScaling" } else { "catScaling" };
                let fallback = if val { "1" } else { "0" };
                plot.kids("axis")
                    .find(|axis| axis.child(scaling).is_some())
                    .or_else(|| plot.kids("axis").find(|axis| axis.attr("id") == Some(fallback)))
            };
            format.vertical_gridlines = role_axis(false).is_some_and(|axis| axis.child("majorGridlines").is_some());
            let gridline_stroke = |val: bool| {
                role_axis(val).and_then(|axis| axis.child("majorGridlines")).map(|grid| {
                    let sp = grid.child("spPr");
                    let ln = sp.and_then(|sp| sp.path(&["ln"]));
                    let surface = crate::chart::read_surface(sp, theme);
                    let hidden = sp.is_some_and(|sp| sp.path(&["ln", "noFill"]).is_some());
                    // Explicitly stated values replace the stored stroke; the writer's default
                    // grey/0.75 pt normalizes to no override, matching the default-free storing.
                    let color = ln.and_then(|ln| ln.child("solidFill")).map(|_| surface.border.filter(|color| *color != [191, 191, 191, 255]));
                    let width = ln.and_then(|ln| ln.attr("w")).and_then(|value| value.parse::<f32>().ok()).map(|width| {
                        let width = width / 12700.0;
                        (width != 0.75).then_some(width)
                    });
                    (hidden, color, width)
                })
            };
            let merge_stroke = |stored: &gridcraft_model::ChartStroke, native: Option<NativeGridline>| {
                let mut stroke = stored.clone();
                if let Some((hidden, color, width)) = native {
                    if hidden {
                        // `noFill` only hides the line: keep the stored colour.
                        stroke.width = Some(0.0);
                    } else {
                        if let Some(color) = color {
                            stroke.color = color;
                        }
                        if let Some(width) = width {
                            stroke.width = width;
                        }
                    }
                }
                stroke
            };
            format.vertical_gridline = merge_stroke(&format.vertical_gridline, gridline_stroke(false));
            format.horizontal_gridline = merge_stroke(&format.horizontal_gridline, gridline_stroke(true));
            // Use the same XML-to-model mapping as the data reader: a hidden non-Pareto series is
            // skipped there, so its fill must not land on the visible series at that model index.
            // Hidden Pareto columns are appended to the model, so keep their fills too.
            let native_series: Vec<&El> = plot
                .path(&["plotAreaRegion"])
                .map(|region| {
                    region
                        .kids("series")
                        .filter(|s| s.attr("layoutId") != Some("paretoLine") && (!hidden_true(s) || kind == ChartKind::Pareto))
                        .collect()
                })
                .unwrap_or_default();
            for (i, native_series) in native_series.into_iter().enumerate() {
                let Some(sp) = native_series.child("spPr") else { continue };
                let surface = crate::chart::read_surface(Some(sp), theme);
                let native_color = sp.child("solidFill").and_then(dml_color);
                if native_color.is_none() && sp.child("noFill").is_none() && surface.gradient.is_none() && surface.pattern.is_none() {
                    continue;
                }
                let stored = format.series.get(&i);
                let base_color = stored.and_then(|style| style.base_fill_color);
                if let Some(base) = base_color {
                    // The native fill carries the override, not the series' own colour. Restore
                    // the recorded base so clearing the override can reach it again.
                    let restored = (base != gridcraft_model::Color::Auto).then_some(base);
                    if let Some(series) = series.get_mut(i) {
                        series.color = restored;
                    }
                }
                // The reader already preserved the native fill's alpha for an RGB `srgbClr`; use
                // it first. A theme/system colour falls back to the broader resolver against the
                // workbook's theme, keeping the colour's own alpha too.
                let fill = surface.fill.or_else(|| solid_fill_rgba(sp, theme));
                // An automatic series writes the palette accent as its native fill: that is not
                // an override, so keep the theme reference (the writer emits `accent(i)` again).
                let automatic = gridcraft_model::Color::Theme(4 + (i % 6) as u8, 0);
                let series_color = series.get(i).and_then(|s| s.color).unwrap_or(automatic);
                let same_as_series = base_color.is_none()
                    && native_color.as_ref() == Some(&series_color)
                    && fill.is_none_or(|fill| fill[3] == 255)
                    && surface.gradient.is_none()
                    && surface.pattern.is_none();
                let native_is_stored_override = base_color.is_some()
                    && stored.and_then(|style| style.fill_color).is_some_and(|stored| fill == Some(stored))
                    && surface.gradient.is_none()
                    && surface.pattern.is_none();
                if same_as_series {
                    let remove = if let Some(style) = format.series.get_mut(&i) {
                        style.fill_color = None;
                        *style == gridcraft_model::ChartSeriesFormat::default()
                    } else {
                        false
                    };
                    if remove {
                        format.series.remove(&i);
                    }
                } else if !native_is_stored_override {
                    let style = format.series.entry(i).or_default();
                    style.fill_color = fill;
                    style.gradient = surface.gradient;
                    style.pattern = surface.pattern;
                }
            }
        }
    }
    let native_labels = series_els
        .iter()
        .find_map(|series| series.child("dataLabels"))
        .or_else(|| root.and_then(|r| r.path(&["chart", "plotArea"])).and_then(|plot| plot.child("dataLabels")));
    if let Some(dl) = native_labels {
        let mut options = format.data_label_options.take().unwrap_or_default();
        if let Some(visibility) = dl.child("visibility") {
            if let Some(value) = visibility.attr_bool("value") {
                options.show_value = value;
            }
            if let Some(value) = visibility.attr_bool("seriesName") {
                options.show_series_name = value;
            }
            if let Some(value) = visibility.attr_bool("categoryName") {
                options.show_category_name = value;
            }
        }
        if let Some(position) = dl.attr("pos").and_then(crate::chart::label_position_to_model) {
            options.position = Some(position.to_string());
        }
        match crate::chart::native_number_format(dl.child("numFmt")) {
            crate::chart::NativeNumberFormat::Code(code) => {
                options.number_format = Some(code.to_string());
                options.number_format_linked = false;
            }
            crate::chart::NativeNumberFormat::Linked => {
                options.number_format = None;
                options.number_format_linked = true;
            }
            crate::chart::NativeNumberFormat::Unstated => {}
        }
        if let Some(separator) = dl.child("separator") {
            options.separator = Some(separator.text.clone());
        }
        crate::chart::merge_native_surface(&mut options.fill, dl.child("spPr"), theme);
        // Native text properties route to the layer that owns each property, exactly as in the
        // classic part, so an edit of an options override still wins at render time.
        let states_effects = crate::chart::part_states_effects(dl);
        let native_text = crate::chart::text_props_from_part(dl, theme);
        format.data_label_options = (!options.is_default()).then_some(options);
        crate::chart::merge_native_data_label_text(&mut format, &native_text, states_effects, true);
    }
    crate::chart::sanitize_chart_format(&mut format);
    // The horizontal gridlines are the value axis's `majorGridlines`, exactly what the writer
    // emitted; the parsed chart's default would otherwise turn them on after every save.
    let gridlines = match root.and_then(|r| r.path(&["chart", "plotArea"])) {
        Some(plot) => plot
            .kids("axis")
            .find(|axis| axis.child("valScaling").is_some() || axis.attr("id") == Some("1"))
            .is_some_and(|axis| axis.child("majorGridlines").is_some()),
        None => dc.gridlines,
    };
    Some(Chart {
        id: 0,
        kind,
        anchor: Default::default(),
        title: dc.title,
        series,
        legend,
        data_labels: dc.data_labels,
        data_table: None,
        gridlines,
        style: 2,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: dc.axis_titles.0.or_else(|| axis_title(false)),
        y_title: dc.axis_titles.1.or_else(|| axis_title(true)),
        source: None,
        by_rows: false,
        pivot: None,
        format,
    })
}

/// The opaque RGBA of a native `solidFill`, resolving theme colours against `theme` and keeping
/// the colour's own `a:alpha`.
fn solid_fill_rgba(sp: &El, theme: &Theme) -> Option<[u8; 4]> {
    let fill = sp.child("solidFill")?;
    let [r, g, b] = crate::drawing::dml_color(fill)?.resolve(theme)?;
    let alpha = ["srgbClr", "schemeClr", "sysClr"]
        .iter()
        .find_map(|tag| fill.child(tag))
        .and_then(|color| color.child_val("alpha"))
        .and_then(|value| value.parse::<f32>().ok())
        .unwrap_or(100_000.0)
        .clamp(0.0, 100_000.0);
    Some([r, g, b, (alpha * 255.0 / 100_000.0).round() as u8])
}

#[cfg(test)]
pub fn read_chartex(root: &El) -> Option<Chart> {
    read_chartex_with_theme(root, &Theme::default())
}

/// Reads a chartex part resolving theme fills against the workbook's own theme.
pub(crate) fn read_chartex_with_theme(root: &El, theme: &Theme) -> Option<Chart> {
    let mut craft = crate::chart::to_craft_el(root);
    if craft.child(craft_xml::Local("chartData")).is_none() {
        craft.push(craft_xml::El::new("chartData").with_child(craft_xml::El::new("data").with_attr("id", "0")));
    }
    let dc = craft_drawingml::chart::chartex::chartex_from(&craft)?;
    from_dml_chartex(dc, Some(root), theme)
}

// ---------------------------------------------------------------- writing

/// Prefix of the hidden defined names chartex formulas go through: a chartex part refers to
/// its data by names (`_xlchart.v1.0`), which the workbook defines, not by references.
pub const NAME_PREFIX: &str = "_xlchart.v1.";

/// `<cx:f>` for a reference: a new hidden workbook name for it (collected in `names`, written
/// with the workbook's defined names). A reference along a row says so; otherwise each column
/// is one level.
fn f_xml(wb: &Workbook, si: usize, f: &str, names: &mut Vec<String>) -> String {
    let row = ref_range(wb, si, f).is_some_and(|(_, r)| r.height() == 1 && r.width() > 1);
    names.push(f.to_string());
    format!("<cx:f{}>{NAME_PREFIX}{}</cx:f>", if row { " dir=\"row\"" } else { "" }, names.len() - 1)
}

/// A reference's sheet and range (for the row/column direction).
fn ref_range(wb: &Workbook, si: usize, f: &str) -> Option<(usize, RangeRef)> {
    let Ok(Expr::Ref(r)) = gridcraft_formula::parse(f) else { return None };
    let sheet = match &r.sheet {
        SheetSel::Current => si,
        SheetSel::Named(n) => wb.sheet_index(n)?,
        SheetSel::Span(..) => return None,
    };
    Some((sheet, r.range()))
}

fn tx_xml(t: &str, wb: &Workbook, si: usize, names: &mut Vec<String>) -> String {
    if ref_range(wb, si, t).is_some() {
        let v = crate::chart::ref_values(wb, si, t).and_then(|v| v.into_iter().next()).map(|v| v.display()).unwrap_or_default();
        format!("<cx:tx><cx:txData>{}<cx:v>{}</cx:v></cx:txData></cx:tx>", f_xml(wb, si, t, names), esc(&v))
    } else {
        format!("<cx:tx><cx:txData><cx:v>{}</cx:v></cx:txData></cx:tx>", esc(&crate::chart::literal_text(t)))
    }
}

/// The chart style part a chartex part comes with: every element at its plain default.
pub fn style_xml() -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<cs:chartStyle xmlns:cs=\"http://schemas.microsoft.com/office/drawing/2012/chartStyle\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" id=\"201\">",
    );
    for e in [
        "axisTitle",
        "categoryAxis",
        "chartArea",
        "dataLabel",
        "dataLabelCallout",
        "dataPoint",
        "dataPoint3D",
        "dataPointLine",
        "dataPointMarker",
        "dataPointMarkerLayout",
        "dataPointWireframe",
        "dataTable",
        "downBar",
        "dropLine",
        "errorBar",
        "floor",
        "gridlineMajor",
        "gridlineMinor",
        "hiLoLine",
        "leaderLine",
        "legend",
        "plotArea",
        "plotArea3D",
        "seriesAxis",
        "seriesLine",
        "title",
        "trendline",
        "trendlineLabel",
        "upBar",
        "valueAxis",
        "wall",
    ] {
        if e == "dataPointMarkerLayout" {
            s.push_str("<cs:dataPointMarkerLayout symbol=\"circle\" size=\"5\"/>");
        } else {
            let _ = write!(
                s,
                "<cs:{e}><cs:lnRef idx=\"0\"/><cs:fillRef idx=\"0\"/><cs:effectRef idx=\"0\"/><cs:fontRef idx=\"minor\"><a:schemeClr val=\"tx1\"/></cs:fontRef></cs:{e}>"
            );
        }
    }
    s.push_str("</cs:chartStyle>");
    s
}

/// The colour style part a chartex part comes with: the theme accents in turn.
pub fn colors_xml() -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<cs:colorStyle xmlns:cs=\"http://schemas.microsoft.com/office/drawing/2012/chartStyle\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" meth=\"cycle\" id=\"10\">",
    );
    for i in 1..=6 {
        let _ = write!(s, "<a:schemeClr val=\"accent{i}\"/>");
    }
    s.push_str("<cs:variation/></cs:colorStyle>");
    s
}

/// ChartEx has no picture-fill relationship in this writer: a surface picture lives in the
/// GridCraft extension. Drop any fallback fill beside it so native fill precedence on reopen
/// cannot replace the picture with the fallback.
fn without_picture_fallback(mut surface: ChartSurface) -> ChartSurface {
    if surface.picture.as_ref().is_some_and(|picture| picture.clone().sanitized().is_some()) {
        surface.fill = None;
        surface.pattern = None;
        surface.gradient = None;
    }
    surface
}

/// The text-format counterpart of [`without_picture_fallback`]: a picture is the native fill
/// slot's winner, so do not emit a solid, gradient, or pattern fallback that would replace it
/// on reopen.
fn text_without_picture_fallback(mut text: ChartTextFormat) -> ChartTextFormat {
    if text.picture.as_ref().is_some_and(|picture| picture.clone().sanitized().is_some()) {
        text.color = None;
        text.pattern = None;
        text.gradient = None;
    }
    text
}

/// A solid fill (and outline, for line-drawn parts like whiskers) as `cx:spPr`.
fn fill_xml(color: &str, line: bool) -> String {
    let ln = if line { format!("<a:ln w=\"9525\"><a:solidFill>{color}</a:solidFill></a:ln>") } else { String::new() };
    format!("<cx:spPr><a:solidFill>{color}</a:solidFill>{ln}</cx:spPr>")
}

/// Light grey for gridlines and the chart border: the text colour at a quarter strength.
const GREY: &str = "<a:schemeClr val=\"tx1\"><a:lumMod val=\"25000\"/><a:lumOff val=\"75000\"/></a:schemeClr>";

fn accent(i: usize) -> String {
    format!("<a:schemeClr val=\"accent{}\"/>", i % 6 + 1)
}

/// Records the series' own colour alongside every fill override, so a later import can tell the
/// native override apart from the base series colour.
fn stored_format(ch: &Chart) -> gridcraft_model::ChartFormat {
    let mut format = ch.format.clone();
    for (i, ser) in ch.series.iter().enumerate() {
        if let Some(style) = format.series.get_mut(&i) {
            if style.fill_color.is_some() || style.gradient.is_some() || style.pattern.is_some() {
                style.base_fill_color = Some(ser.color.unwrap_or_default());
            } else {
                style.base_fill_color = None;
            }
        }
    }
    format
}
/// Chartex part XML for a model chart on sheet `si`. The references it uses are appended to
/// `names` (see [`NAME_PREFIX`]).
#[allow(clippy::cognitive_complexity)] // One linear XML serializer; splitting it would scatter schema order.
pub fn write_chartex(wb: &Workbook, si: usize, ch: &Chart, names: &mut Vec<String>) -> String {
    let hierarchy = matches!(ch.kind, ChartKind::Treemap | ChartKind::Sunburst);
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<cx:chartSpace xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:cx=\"http://schemas.microsoft.com/office/drawing/2014/chartex\"><cx:chartData>",
    );
    for (i, ser) in ch.series.iter().enumerate() {
        let _ = write!(s, "<cx:data id=\"{i}\">");
        if let Some(c) = ser.categories.as_deref().filter(|_| ch.kind != ChartKind::Histogram) {
            let _ = write!(s, "<cx:strDim type=\"cat\">{}</cx:strDim>", f_xml(wb, si, c, names));
        }
        let _ = write!(s, "<cx:numDim type=\"{}\">{}</cx:numDim>", if hierarchy { "size" } else { "val" }, f_xml(wb, si, &ser.values, names));
        s.push_str("</cx:data>");
    }
    s.push_str("</cx:chartData><cx:chart>");
    if let Some(t) = ch.title.as_deref().filter(|t| !t.is_empty()) {
        let _ = write!(s, "<cx:title pos=\"t\" align=\"ctr\" overlay=\"0\"><cx:tx><cx:txData><cx:v>{}</cx:v></cx:txData></cx:tx></cx:title>", esc(t));
    }
    s.push_str("<cx:plotArea><cx:plotAreaRegion>");
    let layout = match ch.kind {
        ChartKind::BoxWhisker => "boxWhisker",
        ChartKind::Waterfall => "waterfall",
        ChartKind::Funnel => "funnel",
        ChartKind::Treemap => "treemap",
        ChartKind::Sunburst => "sunburst",
        _ => "clusteredColumn",
    };
    let pareto = ch.kind == ChartKind::Pareto;
    // Excel stores one clusteredColumn series per value column and a paretoLine for each,
    // hiding every column after the first. Opening a Pareto made from two value columns in
    // Excel 365 and saving it keeps that shape (observed 2026-10-18); the hidden series are
    // part of Excel's own file, so they stay here too.
    for (i, ser) in ch.series.iter().enumerate() {
        // Excel shows the first Pareto series and hides the rest.
        let hidden = if pareto && i > 0 { " hidden=\"1\"" } else { "" };
        let _ = write!(s, "<cx:series layoutId=\"{layout}\" uniqueId=\"{{00000000-0000-0000-0000-{:08X}{i:04X}}}\"{hidden}>", ch.id);
        if let Some(n) = &ser.name {
            s.push_str(&tx_xml(n, wb, si, names));
        }
        // Fills are written out: they don't come from the style part. Waterfall decreases and
        // treemap/sunburst boxes get their own colours.
        let color = ser.color.as_ref().and_then(|c| srgb(c, &wb.theme)).unwrap_or_else(|| accent(i));
        let custom_fill = ch.format.series.get(&i).map(|style| gridcraft_model::ChartSurface {
            fill: style.fill_color,
            gradient: style.gradient.clone(),
            pattern: style.pattern.clone(),
            ..Default::default()
        });
        let plain_custom_fill =
            custom_fill.as_ref().is_some_and(|surface| surface.pattern.is_none() && surface.gradient.is_none() && surface.picture.is_none());
        if let Some(mut xml) = custom_fill.filter(|surface| !surface.is_default()).map(|surface| crate::chart::surface_xml(&surface, "cx")) {
            // Box-whisker series always carry their outline (`a:ln`); a plain custom fill keeps it.
            if ch.kind == ChartKind::BoxWhisker && plain_custom_fill && !xml.contains("<a:ln ") {
                let ln = format!("<a:ln w=\"9525\"><a:solidFill>{color}</a:solidFill></a:ln>");
                xml = xml.replace("</cx:spPr>", &format!("{ln}</cx:spPr>"));
            }
            s.push_str(&xml);
        } else {
            s.push_str(&fill_xml(&color, ch.kind == ChartKind::BoxWhisker));
        }
        let points = || crate::chart::ref_values(wb, si, &ser.values).unwrap_or_default().into_iter().take(10_000).enumerate();
        match ch.kind {
            ChartKind::Waterfall => {
                for (j, v) in points() {
                    if v.as_f64().is_some_and(|n| n < 0.0) {
                        let _ = write!(s, "<cx:dataPt idx=\"{j}\">{}</cx:dataPt>", fill_xml(&accent(i + 1), false));
                    }
                }
            }
            ChartKind::Treemap | ChartKind::Sunburst if ser.color.is_none() => {
                for (j, _) in points() {
                    let _ = write!(s, "<cx:dataPt idx=\"{j}\">{}</cx:dataPt>", fill_xml(&accent(j), false));
                }
            }
            _ => {}
        }
        if ch.data_labels {
            s.push_str(&data_labels_xml(ch));
        }
        let _ = write!(s, "<cx:dataId val=\"{i}\"/>");
        match ch.kind {
            ChartKind::Histogram => s.push_str("<cx:layoutPr><cx:binning intervalClosed=\"r\"/></cx:layoutPr>"),
            ChartKind::BoxWhisker => {
                let method = match ser.quartiles {
                    QuartileMethod::Exclusive => "exclusive",
                    QuartileMethod::Inclusive => "inclusive",
                };
                let _ = write!(
                    s,
                    "<cx:layoutPr><cx:visibility meanLine=\"0\" meanMarker=\"1\" nonoutliers=\"0\" outliers=\"1\"/><cx:statistics quartileMethod=\"{method}\"/></cx:layoutPr>"
                );
            }
            ChartKind::Treemap => s.push_str("<cx:layoutPr><cx:parentLabelLayout val=\"overlapping\"/></cx:layoutPr>"),
            ChartKind::Pareto => {
                if ser.categories.is_some() {
                    s.push_str("<cx:layoutPr><cx:aggregation/></cx:layoutPr>");
                } else {
                    s.push_str("<cx:layoutPr><cx:binning intervalClosed=\"r\"/></cx:layoutPr>");
                }
            }
            _ => {}
        }
        if pareto {
            s.push_str("<cx:axisId val=\"1\"/>");
        }
        s.push_str("</cx:series>");
        if pareto {
            let _ = write!(
                s,
                "<cx:series layoutId=\"paretoLine\" ownerIdx=\"{}\" uniqueId=\"{{00000000-0000-0000-0000-{:08X}{:04X}}}\"><cx:axisId val=\"2\"/></cx:series>",
                i * 2,
                ch.id,
                0x8000 + i
            );
        }
    }
    s.push_str("</cx:plotAreaRegion>");
    let gap = match ch.kind {
        ChartKind::Histogram | ChartKind::Pareto => Some("0"),
        ChartKind::BoxWhisker => Some("1"),
        ChartKind::Waterfall => Some("0.5"),
        ChartKind::Funnel => Some("0.06"),
        _ => None,
    };
    let title = |t: Option<&str>| {
        t.filter(|t| !t.is_empty())
            .map(|t| format!("<cx:title><cx:tx><cx:txData><cx:v>{}</cx:v></cx:txData></cx:tx></cx:title>", esc(t)))
            .unwrap_or_default()
    };
    if let Some(gap) = gap {
        let _ = write!(
            s,
            "<cx:axis id=\"0\"><cx:catScaling gapWidth=\"{}\"/>{}{}<cx:tickLabels/></cx:axis>",
            esc_attr(gap),
            title(ch.x_title.as_deref()),
            if ch.format.vertical_gridlines { gridline_xml(&ch.format.vertical_gridline) } else { String::new() }
        );
        if ch.kind != ChartKind::Funnel {
            let _ = write!(
                s,
                "<cx:axis id=\"1\"><cx:valScaling/>{}{}<cx:tickLabels/></cx:axis>",
                title(ch.y_title.as_deref()),
                if ch.gridlines { gridline_xml(&ch.format.horizontal_gridline) } else { String::new() }
            );
        }
    }
    // `CT_PlotArea` orders the axis elements before `spPr`: the plot-area surface written first
    // would leave the file out of schema order and Excel repairs or drops the chart on open.
    if pareto {
        s.push_str("<cx:axis id=\"2\"><cx:valScaling max=\"1\" min=\"0\"/><cx:units unit=\"percentage\"/><cx:tickLabels/></cx:axis>");
    }
    let plot_area = without_picture_fallback(ch.format.plot_area.clone());
    s.push_str(&crate::chart::surface_xml(&plot_area, "cx"));
    s.push_str("</cx:plotArea>");
    let pos = match ch.legend {
        LegendPos::None => None,
        LegendPos::Bottom => Some("b"),
        LegendPos::Top => Some("t"),
        LegendPos::Left => Some("l"),
        LegendPos::Right => Some("r"),
    };
    if let Some(p) = pos {
        let legend = without_picture_fallback(ch.format.legend.clone());
        let surface = crate::chart::surface_xml(&legend, "cx");
        if surface.is_empty() {
            let _ = write!(s, "<cx:legend pos=\"{p}\" align=\"ctr\" overlay=\"{}\"/>", u8::from(ch.format.legend_overlay));
        } else {
            let _ = write!(s, "<cx:legend pos=\"{p}\" align=\"ctr\" overlay=\"{}\">{surface}</cx:legend>", u8::from(ch.format.legend_overlay));
        }
    }
    s.push_str("</cx:chart>");
    // A white chart area with a light border, like other charts.
    if ch.format.chart_area == Default::default() {
        let _ = write!(
            s,
            "<cx:spPr><a:solidFill><a:schemeClr val=\"bg1\"/></a:solidFill><a:ln w=\"9525\"><a:solidFill>{GREY}</a:solidFill></a:ln></cx:spPr>"
        );
    } else {
        // ChartEx has no picture-fill relationship in this writer: a picture lives in the
        // GridCraft extension below. Do not emit a native white/other fallback beside it, or
        // native fill precedence on reopen would replace the whole fill slot and drop the
        // picture.
        let mut chart_area = without_picture_fallback(ch.format.chart_area.clone());
        let has_picture = chart_area.picture.as_ref().is_some_and(|picture| picture.clone().sanitized().is_some());
        if !has_picture && chart_area.fill.is_none() {
            chart_area.fill = Some([255, 255, 255, 255]);
        }
        s.push_str(&crate::chart::surface_xml(&chart_area, "cx"));
    }
    // Chartex has no picture-fill relationship in this writer: keep every picture in the
    // recoverable extension instead of silently dropping an edit the Format pane accepted.
    s.push_str(&crate::chart::format_extension_native(&stored_format(ch), "cx", &std::collections::HashSet::new()));
    s.push_str("</cx:chartSpace>");
    s
}

/// A series' chartex `cx:dataLabels`: the model's options where set, otherwise the value-only
/// default. Chartex has no percentage or legend-key visibility.
fn data_labels_xml(ch: &Chart) -> String {
    let options = ch.format.data_label_options.as_ref();
    let mut s = String::from("<cx:dataLabels");
    if let Some(position) = options.and_then(|options| options.position.as_deref()).and_then(crate::chart::label_position_to_xml) {
        let _ = write!(s, " pos=\"{position}\"");
    }
    s.push('>');
    match options {
        Some(options) => {
            if options.number_format_linked {
                s.push_str("<cx:numFmt formatCode=\"General\" sourceLinked=\"1\"/>");
            } else if let Some(number_format) = options.number_format.as_deref().filter(|format| !format.is_empty()) {
                let _ = write!(s, "<cx:numFmt formatCode=\"{}\" sourceLinked=\"0\"/>", esc_attr(number_format));
            }
            let fill = without_picture_fallback(options.fill.clone());
            s.push_str(&crate::chart::surface_xml(&fill, "cx"));
            let mut merged = ch.format.text.get("data_labels").cloned().unwrap_or_default();
            crate::chart::merge_text_props(&mut merged, &options.text);
            let merged = text_without_picture_fallback(merged);
            if crate::chart::text_has_props(&merged) {
                s.push_str(&crate::chart::text_txpr(Some(&merged), "cx"));
            }
            let _ = write!(
                s,
                "<cx:visibility seriesName=\"{}\" categoryName=\"{}\" value=\"{}\"/>",
                u8::from(options.show_series_name),
                u8::from(options.show_category_name),
                u8::from(options.show_value)
            );
            if let Some(separator) = &options.separator {
                let _ = write!(s, "<cx:separator>{}</cx:separator>", esc(separator));
            }
        }
        None => {
            let role = ch.format.text.get("data_labels").cloned().unwrap_or_default();
            let role = text_without_picture_fallback(role);
            if crate::chart::text_has_props(&role) {
                s.push_str(&crate::chart::text_txpr(Some(&role), "cx"));
            }
            s.push_str("<cx:visibility seriesName=\"0\" categoryName=\"0\" value=\"1\"/>");
        }
    }
    s.push_str("</cx:dataLabels>");
    s
}

/// A native gridline stroke: whether it is hidden, plus the explicitly stated colour and width
/// (each `None` when the native element does not state it).
type NativeGridline = (bool, Option<Option<[u8; 4]>>, Option<Option<f32>>);

fn gridline_xml(stroke: &gridcraft_model::ChartStroke) -> String {
    if stroke.color.is_none() && stroke.width.is_none() {
        return format!("<cx:majorGridlines><cx:spPr><a:ln w=\"9525\"><a:solidFill>{GREY}</a:solidFill></a:ln></cx:spPr></cx:majorGridlines>");
    }
    let surface = gridcraft_model::ChartSurface {
        border: Some(stroke.color.unwrap_or([191, 191, 191, 255])),
        border_width: Some(stroke.width.unwrap_or(0.75)),
        ..Default::default()
    };
    format!("<cx:majorGridlines>{}</cx:majorGridlines>", crate::chart::surface_xml(&surface, "cx"))
}

#[cfg(test)]
mod quartile_tests {
    use super::*;

    /// A chart-area picture lives in the GridCraft extension (ChartEx has no picture relationship
    /// in this writer); the native part must not carry a fallback fill that wins on reopen.
    #[test]
    fn a_chart_area_picture_survives_repeated_chartex_saves() {
        let xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"/></cx:plotAreaRegion></cx:plotArea></cx:chart></cx:chartSpace>"#;
        let mut chart = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        chart.format.chart_area.picture = Some(gridcraft_model::ChartPictureFill {
            data: std::sync::Arc::new(vec![0x89, b'P', b'N', b'G']),
            mime: "image/png".into(),
            ..Default::default()
        });
        let saved = write_chartex(&Workbook::default(), 0, &chart, &mut Vec::new());
        assert!(saved.contains("<cx:spPr></cx:spPr>"), "the chart area writes no fallback fill: {saved}");
        let mut back = read_chartex(&crate::xml::parse(saved.as_bytes()).unwrap()).unwrap();
        assert!(back.format.chart_area.picture.is_some(), "the chart-area picture survives a reopen: {saved}");
        back.format.chart_area.fill = None;
        let again = write_chartex(&Workbook::default(), 0, &back, &mut Vec::new());
        let back = read_chartex(&crate::xml::parse(again.as_bytes()).unwrap()).unwrap();
        assert!(back.format.chart_area.picture.is_some(), "a second save keeps the chart-area picture");
    }

    /// Plot area, visible legend, and data-label surfaces share the fill slot with pictures.
    /// Their native serializer must not write a fallback fill beside an extension-only picture,
    /// or native precedence drops it on reopen.
    #[test]
    fn pictured_plot_area_legend_and_label_surfaces_survive_repeated_chartex_saves() {
        let xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"/></cx:plotAreaRegion></cx:plotArea></cx:chart></cx:chartSpace>"#;
        let mut chart = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        let picture = || gridcraft_model::ChartPictureFill {
            data: std::sync::Arc::new(vec![0x89, b'P', b'N', b'G']),
            mime: "image/png".into(),
            ..Default::default()
        };
        chart.legend = LegendPos::Bottom;
        chart.data_labels = true;
        chart.format.plot_area = ChartSurface { fill: Some([0xC8, 0x00, 0x00, 255]), picture: Some(picture()), ..Default::default() };
        chart.format.legend = ChartSurface { fill: Some([0x00, 0xC8, 0x00, 255]), picture: Some(picture()), ..Default::default() };
        chart.format.data_label_options = Some(gridcraft_model::ChartDataLabels {
            fill: ChartSurface { fill: Some([0x00, 0x00, 0xC8, 255]), picture: Some(picture()), ..Default::default() },
            ..Default::default()
        });
        let saved = write_chartex(&Workbook::default(), 0, &chart, &mut Vec::new());
        assert!(
            !saved.contains("C80000") && !saved.contains("00C800") && !saved.contains("0000C8"),
            "pictured surfaces write no fallback solid fill: {saved}"
        );
        let mut back = read_chartex(&crate::xml::parse(saved.as_bytes()).unwrap()).unwrap();
        for round in 0..2 {
            assert!(back.format.plot_area.picture.is_some(), "plot-area picture on round {round}: {saved}");
            assert!(back.format.legend.picture.is_some(), "legend picture on round {round}: {saved}");
            assert!(
                back.format.data_label_options.as_ref().is_some_and(|options| options.fill.picture.is_some()),
                "data-label picture on round {round}: {saved}"
            );
            let saved = write_chartex(&Workbook::default(), 0, &back, &mut Vec::new());
            back = read_chartex(&crate::xml::parse(saved.as_bytes()).unwrap()).unwrap();
        }
    }

    #[test]
    fn a_stored_label_role_picture_survives_a_text_override_reopen() {
        let xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"/></cx:plotAreaRegion></cx:plotArea></cx:chart></cx:chartSpace>"#;
        let mut chart = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        chart.data_labels = true;
        chart.format.text.insert(
            "data_labels".into(),
            ChartTextFormat {
                picture: Some(gridcraft_model::ChartPictureFill {
                    data: std::sync::Arc::new(vec![0x89, b'P', b'N', b'G']),
                    mime: "image/png".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        chart.format.data_label_options = Some(gridcraft_model::ChartDataLabels {
            text: ChartTextFormat { color: Some([255, 0, 0, 255]), ..Default::default() },
            ..Default::default()
        });
        let saved = write_chartex(&Workbook::default(), 0, &chart, &mut Vec::new());
        let mut back = read_chartex(&crate::xml::parse(saved.as_bytes()).unwrap()).unwrap();
        assert!(back.format.text.get("data_labels").and_then(|text| text.picture.as_ref()).is_some(), "role picture survives: {saved}");
        if let Some(options) = back.format.data_label_options.as_mut() {
            options.text.color = None;
        }
        let again = write_chartex(&Workbook::default(), 0, &back, &mut Vec::new());
        let back = read_chartex(&crate::xml::parse(again.as_bytes()).unwrap()).unwrap();
        assert!(back.format.text.get("data_labels").and_then(|text| text.picture.as_ref()).is_some(), "clearing the override exposes the picture");
    }

    #[test]
    fn default_white_chart_area_survives_repeated_chartex_saves() {
        let xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"/></cx:plotAreaRegion></cx:plotArea></cx:chart><cx:spPr><a:solidFill><a:schemeClr val="bg1"/></a:solidFill><a:ln w="9525"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill></a:ln></cx:spPr></cx:chartSpace>"#;
        let parsed = crate::xml::parse(xml.as_bytes()).unwrap();
        let mut chart = read_chartex(&parsed).unwrap();
        for _ in 0..2 {
            let saved = write_chartex(&Workbook::default(), 0, &chart, &mut Vec::new());
            assert!(saved.contains("<a:solidFill><a:srgbClr val=\"FFFFFF\""), "default white fill missing after save: {saved}");
            chart = read_chartex(&crate::xml::parse(saved.as_bytes()).unwrap()).unwrap();
        }
    }

    #[test]
    fn native_chartex_strokes_follow_chart_format_validation_limits() {
        for (width, expected) in [("NaN", None), ("inf", None), ("-12700", None), ("266700", None), ("0", Some(0.0)), ("254000", Some(20.0))] {
            let xml = format!(
                r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:spPr><a:ln w="{width}"/></cx:spPr><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"/></cx:plotAreaRegion><cx:spPr><a:ln w="{width}"/></cx:spPr><cx:axis id="1"><cx:majorGridlines><cx:spPr><a:ln w="{width}"/></cx:spPr></cx:majorGridlines></cx:axis></cx:plotArea></cx:chart></cx:chartSpace>"#
            );
            let root = crate::xml::parse(xml.as_bytes()).unwrap();
            let chart = read_chartex(&root).unwrap();
            assert_eq!(chart.format.chart_area.border_width, expected, "chart border: {width}");
            assert_eq!(chart.format.plot_area.border_width, expected, "plot border: {width}");
            assert_eq!(chart.format.horizontal_gridline.width, expected, "gridlines: {width}");
        }
    }

    /// A native ChartEx file may number its axes arbitrarily; the roles come from `valScaling` and
    /// `catScaling`, not from GridCraft's own ids 0 and 1.
    #[test]
    fn chartex_axes_are_read_by_role_not_by_id() {
        let xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"/></cx:plotAreaRegion><cx:axis id="7"><cx:valScaling/><cx:majorGridlines><cx:spPr><a:ln w="25400"><a:solidFill><a:srgbClr val="010203"/></a:solidFill></a:ln></cx:spPr></cx:majorGridlines></cx:axis><cx:axis id="9"><cx:catScaling/><cx:majorGridlines/></cx:axis></cx:plotArea></cx:chart></cx:chartSpace>"#;
        let chart = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert!(chart.gridlines, "the value axis carries the horizontal gridlines");
        assert!(chart.format.vertical_gridlines, "the category axis carries the vertical gridlines");
        assert_eq!(chart.format.horizontal_gridline.width, Some(2.0), "and its stroke survives: {:?}", chart.format.horizontal_gridline);
        assert_eq!(chart.format.horizontal_gridline.color, Some([1, 2, 3, 255]));
    }

    #[test]
    fn box_whisker_reads_quartile_method_and_defaults() {
        for (statistics, expected) in [
            ("", QuartileMethod::Exclusive),
            ("<cx:statistics/>", QuartileMethod::Exclusive),
            (r#"<cx:statistics quartileMethod="unknown"/>"#, QuartileMethod::Exclusive),
            (r#"<cx:statistics quartileMethod="exclusive"/>"#, QuartileMethod::Exclusive),
            (r#"<cx:statistics quartileMethod="inclusive"/>"#, QuartileMethod::Inclusive),
        ] {
            let xml = format!(
                r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex"><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"><cx:layoutPr>{statistics}</cx:layoutPr></cx:series></cx:plotAreaRegion></cx:plotArea></cx:chart></cx:chartSpace>"#
            );
            let root = crate::xml::parse(xml.as_bytes()).unwrap();
            let chart = read_chartex(&root).unwrap();
            assert_eq!(chart.series[0].quartiles, expected);
        }
    }
    /// The native fill's own alpha (for an RGB `srgbClr`) must survive instead of being replaced
    /// with opaque red and then dropped as equal to the series colour.
    #[test]
    fn a_native_srgb_fill_keeps_its_alpha() {
        let xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"><cx:spPr><a:solidFill><a:srgbClr val="C80000"><a:alpha val="50000"/></a:srgbClr></a:solidFill></cx:spPr></cx:series></cx:plotAreaRegion></cx:plotArea></cx:chart></cx:chartSpace>"#;
        let chart = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert_eq!(chart.format.series.get(&0).and_then(|style| style.fill_color), Some([0xC8, 0, 0, 128]));
        let saved = write_chartex(&Workbook::default(), 0, &chart, &mut Vec::new());
        assert!(saved.contains("C80000") && saved.contains("<a:alpha"), "the override keeps its alpha: {saved}");
        let back = read_chartex(&crate::xml::parse(saved.as_bytes()).unwrap()).unwrap();
        assert_eq!(back.format.series.get(&0).and_then(|style| style.fill_color), Some([0xC8, 0, 0, 128]));
    }

    /// A theme fill resolves against the workbook's theme, not the default theme.
    #[test]
    fn a_native_theme_fill_resolves_against_the_workbook_theme() {
        let mut format = gridcraft_model::ChartFormat::default();
        format.series.insert(0, gridcraft_model::ChartSeriesFormat { base_fill_color: Some(gridcraft_model::Color::Auto), ..Default::default() });
        let ext = crate::chart::format_extension(&format, "cx");
        let xml = format!(
            r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"><cx:spPr><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></cx:spPr></cx:series></cx:plotAreaRegion></cx:plotArea></cx:chart>{ext}</cx:chartSpace>"#
        );
        let mut theme = Theme::default();
        theme.colors[4] = 0x00C853;
        let chart = read_chartex_with_theme(&crate::xml::parse(xml.as_bytes()).unwrap(), &theme).unwrap();
        assert_eq!(
            chart.format.series.get(&0).and_then(|style| style.fill_color),
            Some([0x00, 0xC8, 0x53, 255]),
            "accent1 comes from the workbook theme, not the default blue"
        );
    }

    /// An automatic series writes its accent natively; reading it back must keep the theme
    /// reference rather than turning the resolved accent into an explicit override.
    #[test]
    fn an_automatic_accent_fill_is_not_imported_as_an_override() {
        let xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"><cx:spPr><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></cx:spPr></cx:series></cx:plotAreaRegion></cx:plotArea></cx:chart></cx:chartSpace>"#;
        let mut theme = Theme::default();
        theme.colors[4] = 0x00C853;
        let chart = read_chartex_with_theme(&crate::xml::parse(xml.as_bytes()).unwrap(), &theme).unwrap();
        assert!(chart.format.series.get(&0).and_then(|style| style.fill_color).is_none(), "the automatic accent stays a theme reference");
        let saved = write_chartex(&Workbook::default(), 0, &chart, &mut Vec::new());
        assert!(saved.contains(r#"<a:schemeClr val="accent1"/>"#), "saving keeps the accent reference: {saved}");
    }

    /// An opaque override on an automatic series must not become the series' own colour: clearing
    /// the override has to restore the automatic fill, not write the old override natively again.
    #[test]
    fn chartex_fill_override_keeps_the_automatic_base() {
        let wb = Workbook::default();
        let mut chart = Chart {
            id: 0,
            kind: ChartKind::BoxWhisker,
            anchor: Default::default(),
            title: None,
            series: vec![Series { values: String::new(), ..Default::default() }],
            legend: LegendPos::None,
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
        chart.format.series.insert(0, gridcraft_model::ChartSeriesFormat { fill_color: Some([255, 0, 0, 255]), ..Default::default() });
        let xml = write_chartex(&wb, 0, &chart, &mut Vec::new());
        assert!(xml.contains("FF0000"), "the override is still written natively: {xml}");

        let mut reopened = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert_eq!(reopened.series[0].color, None, "the base stays automatic");
        assert_eq!(reopened.format.series[&0].fill_color, Some([255, 0, 0, 255]), "the override survives");

        reopened.format.series.get_mut(&0).unwrap().fill_color = None;
        let cleared = write_chartex(&wb, 0, &reopened, &mut Vec::new());
        assert!(!cleared.contains("FF0000"), "clearing the override drops the red fill: {cleared}");
    }
}
