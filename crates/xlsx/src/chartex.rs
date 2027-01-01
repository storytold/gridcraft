//! Office 2016 chart types (histogram, box & whisker, waterfall, funnel, treemap, sunburst),
//! which files keep as `cx:chartSpace` "chartex" parts (`xl/charts/chartExN.xml`) rather than
//! DrawingML chart parts.

use std::{collections::HashMap, fmt::Write as _};

use gridcraft_core::RangeRef;
use gridcraft_formula::{Expr, SheetSel};
use gridcraft_model::{Chart, ChartKind, LegendPos, QuartileMethod, Series, Workbook};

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

/// The axis title a native ChartEx axis writes, if any.
fn chartex_axis_title(root: Option<&El>, is_val: bool) -> Option<String> {
    let pa = root?.path(&["chart", "plotArea"])?;
    let ax = pa.kids("axis").find(|a| if is_val { a.child("valScaling").is_some() } else { a.child("catScaling").is_some() })?;
    let title = ax.child("title")?;
    if let Some(v) = title.path(&["tx", "txData", "v"]).map(|v| v.text.trim()).filter(|t| !t.is_empty()) {
        return Some(v.to_string());
    }
    let rich = title.path(&["tx", "rich"])?;
    let text: String =
        rich.kids("p").map(|p| p.kids("r").filter_map(|r| r.child("t")).map(|t| t.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n");
    (!text.trim().is_empty()).then_some(text)
}

/// The gridline stroke a native ChartEx axis writes, merged over the stored stroke.
fn native_grid_stroke(axis: Option<&El>, stored: &gridcraft_model::ChartStroke) -> gridcraft_model::ChartStroke {
    let Some(grid) = axis.and_then(|axis| axis.child("majorGridlines")) else {
        return stored.clone();
    };
    let sp = grid.child("spPr");
    let surface = crate::chart::read_surface(sp);
    let hidden = sp.is_some_and(|sp| sp.path(&["ln", "noFill"]).is_some());
    let mut out = stored.clone();
    if hidden {
        // noFill hides the stroke but preserves the stored colour and width.
        if surface.border_width.is_some() {
            out.width = surface.border_width;
        }
    } else {
        if let Some(color) = surface.border {
            // Native files write automatic grey explicitly; only treat it as
            // automatic when no explicit colour was stored.
            out.color = if color == [191, 191, 191, 255] && stored.color.is_none() { None } else { Some(color) };
        }
        if let Some(width) = surface.border_width {
            out.width = (width != 0.75).then_some(width);
        }
    }
    out
}

/// Match craft-drawingml's boolean rule: only true literals hide a series. An explicit
/// hidden="0" is visible and must stay paired with its parsed series by index.
fn hidden_true(e: &El) -> bool {
    matches!(e.attr("hidden").map(str::trim), Some("1" | "true" | "on" | "t"))
}

/// Merge the native ChartEx surfaces, axes and series styling into the stored chart format.
fn merge_native_chartex(root: &El, kind: ChartKind, series_els: &[&El], series: &mut [Series], format: &mut gridcraft_model::ChartFormat) {
    if let Some(legend) = root.path(&["chart", "legend"]) {
        format.legend_overlay = legend.flag("overlay", false);
    }
    crate::chart::merge_native_surface(&mut format.legend, root.path(&["chart", "legend", "spPr"]));
    crate::chart::merge_native_surface(&mut format.chart_area, root.child("spPr"));
    if let Some(plot) = root.path(&["chart", "plotArea"]) {
        crate::chart::merge_native_surface(&mut format.plot_area, plot.child("spPr"));
        // ChartEx axis ids are unsigned identifiers, not role codes: pick the axes by their
        // scaling element, as the title reader above does, and fall back to GridCraft's own
        // ids 0 and 1 only when a role has no scaling child.
        let role_axis = |val: bool| {
            let scaling = if val { "valScaling" } else { "catScaling" };
            let fallback = if val { "1" } else { "0" };
            plot.kids("axis").find(|axis| axis.child(scaling).is_some()).or_else(|| plot.kids("axis").find(|axis| axis.attr("id") == Some(fallback)))
        };
        format.vertical_gridlines = role_axis(false).is_some_and(|axis| axis.child("majorGridlines").is_some());
        // The same stroke read as the value axis, applied to the category axis: the writer
        // emits `vertical_gridline` into the category majorGridlines.
        let vertical_stored = format.vertical_gridline.clone();
        let horizontal_stored = format.horizontal_gridline.clone();
        format.vertical_gridline = native_grid_stroke(role_axis(false), &vertical_stored);
        format.horizontal_gridline = native_grid_stroke(role_axis(true), &horizontal_stored);
        // Pair native fills with the same series order the model uses: visible series, then
        // hidden Pareto columns. Other hidden series are omitted by the chart parser too.
        let mut native_series: Vec<&El> = series_els.to_vec();
        if kind == ChartKind::Pareto {
            native_series.extend(
                plot.path(&["plotAreaRegion"])
                    .into_iter()
                    .flat_map(|region| region.kids("series"))
                    .filter(|s| s.attr("layoutId") != Some("paretoLine") && hidden_true(s)),
            );
        }
        for (i, native_series) in native_series.into_iter().enumerate() {
            let Some(sp) = native_series.child("spPr") else { continue };
            let surface = crate::chart::read_surface(Some(sp));
            if sp.child("effectLst").is_some() {
                let stored_effects = format.series.get(&i).map(|style| style.effects.clone()).unwrap_or_default();
                let fallback = surface.fill.or(surface.border);
                if !crate::chart::effects_equivalent(&stored_effects, &surface.effects, fallback) {
                    format.series.entry(i).or_default().effects = surface.effects.clone();
                }
            }
            if sp.path(&["solidFill"]).is_none() && sp.child("noFill").is_none() && surface.gradient.is_none() && surface.pattern.is_none() {
                continue;
            }
            let native_color = sp.child("solidFill").and_then(dml_color);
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
            let fill = surface.fill;
            let series_color = series.get(i).and_then(|series| series.color.as_ref());
            let automatic_accent = gridcraft_model::Color::Theme(4 + (i % 6) as u8, 0);
            let same_as_series = base_color.is_none()
                && (native_color.as_ref() == series_color || (series_color.is_none() && native_color.as_ref() == Some(&automatic_accent)))
                && fill.is_none_or(|fill| fill[3] == 255)
                && surface.gradient.is_none()
                && surface.pattern.is_none();
            let native_is_stored_override = base_color.is_some()
                && stored.is_some_and(|style| style.gradient.is_none() && style.pattern.is_none())
                && native_color.is_some_and(|color| {
                    stored.and_then(|style| style.fill_color).is_some_and(|rgb| color == gridcraft_model::Color::rgb(rgb[0], rgb[1], rgb[2]))
                        && fill.is_none_or(|fill| stored.and_then(|style| style.fill_color).is_some_and(|rgb| rgb[3] == fill[3]))
                })
                && fill.is_none_or(|fill| fill[3] == 255)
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

pub(crate) fn from_dml_chartex(dc: craft_drawingml::chart::Chart, root: Option<&El>) -> Option<Chart> {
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
    let mut format = root.and_then(crate::chart::read_custom_format).unwrap_or_default();
    if let Some(root) = root {
        merge_native_chartex(root, kind, &series_els, &mut series, &mut format);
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
        if let Some(num_fmt) = dl.child("numFmt") {
            options.number_format = crate::chart::unlinked_number_format(num_fmt).map(str::to_string);
        }
        if let Some(separator) = dl.child("separator") {
            options.separator = Some(separator.text.clone());
        }
        crate::chart::merge_native_surface(&mut options.fill, dl.child("spPr"));
        // Native text properties belong to the chart-wide role, exactly as in the classic part:
        // copying them into the options would mask role edits (Home ▸ Font) after a reopen. The
        // native txPr is the *effective* style — the role with the options override merged in —
        // while the extension keeps both. When the stored pair already reproduces it, leave the
        // role alone: importing it would overwrite a 9 pt role with its 20 pt override and stick
        // after the override is cleared. With no extension the stored role is empty and the
        // native style imports as before.
        let native_text = crate::chart::text_props_from_part(dl);
        let states_effects = crate::chart::part_states_effects(dl);
        let base = format.text.get("chart").cloned().unwrap_or_default();
        crate::chart::reconcile_label_role(
            format.text.entry("data_labels".to_string()).or_default(),
            Some(&mut options.text),
            &native_text,
            states_effects,
            Some(&base),
        );
        format.data_label_options = (!options.is_default()).then_some(options);
    }
    // The base-colour marker is persistence-only; the restored series colour is in `series`.
    for style in format.series.values_mut() {
        style.base_fill_color = None;
    }
    crate::chart::sanitize_chart_format(&mut format);
    strip_picture_fills(&mut format);
    // The horizontal gridlines are the value axis's `majorGridlines`, exactly what the writer
    // emitted; the parsed chart's default would otherwise turn them on after every save. Pick the
    // axis the same way `role_axis(true)` does — a scaling child first, the id fallback only
    // when no value-scaling axis exists — so a category axis with id 1 cannot win the visibility
    // read while the stroke reader reads the value axis.
    let gridlines = match root.and_then(|r| r.path(&["chart", "plotArea"])) {
        Some(plot) => plot
            .kids("axis")
            .find(|axis| axis.child("valScaling").is_some())
            .or_else(|| plot.kids("axis").find(|axis| axis.attr("id") == Some("1")))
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
        x_title: dc.axis_titles.0.or_else(|| chartex_axis_title(root, false)),
        y_title: dc.axis_titles.1.or_else(|| chartex_axis_title(root, true)),
        source: None,
        by_rows: false,
        pivot: None,
        format,
    })
}

/// ChartEx regeneration writes no picture fills, so drop any picture fill admitted by a GridCraft
/// extension instead of carrying state the writer would silently lose on save.
fn strip_picture_fills(format: &mut gridcraft_model::ChartFormat) {
    fn surface(surface: &mut gridcraft_model::ChartSurface) {
        surface.picture = None;
    }
    fn text(text: &mut gridcraft_model::ChartTextFormat) {
        text.picture = None;
    }
    surface(&mut format.chart_area);
    surface(&mut format.plot_area);
    surface(&mut format.legend);
    for role in format.text.values_mut() {
        text(role);
    }
    if let Some(options) = format.data_label_options.as_mut() {
        surface(&mut options.fill);
        text(&mut options.text);
        for point in options.points.values_mut() {
            surface(&mut point.fill);
            text(&mut point.text);
        }
    }
    for style in format.series.values_mut() {
        style.picture = None;
        for label in style.label_points.values_mut() {
            surface(&mut label.fill);
            text(&mut label.text);
        }
    }
}

pub fn read_chartex(root: &El) -> Option<Chart> {
    let mut craft = crate::chart::to_craft_el(root);
    if craft.child(craft_xml::Local("chartData")).is_none() {
        craft.push(craft_xml::El::new("chartData").with_child(craft_xml::El::new("data").with_attr("id", "0")));
    }
    let dc = craft_drawingml::chart::chartex::chartex_from(&craft)?;
    from_dml_chartex(dc, Some(root))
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

/// An automatic series fill: a theme accent reference, with the cycle luminance transforms
/// matching `Theme::series_color`.
fn automatic_fill_xml(theme: &gridcraft_model::Theme, i: usize) -> String {
    let (slot, tint) = theme.series_accent(i);
    let accent = slot - 3;
    if tint == 0.0 {
        return format!("<a:schemeClr val=\"accent{accent}\"/>");
    }
    let (lum_mod, lum_off) = if tint > 0.0 {
        (((1.0 - tint) * 100_000.0).round() as i64, (tint * 100_000.0).round() as i64)
    } else {
        (((1.0 + tint) * 100_000.0).round() as i64, 0)
    };
    format!("<a:schemeClr val=\"accent{accent}\"><a:lumMod val=\"{lum_mod}\"/><a:lumOff val=\"{lum_off}\"/></a:schemeClr>")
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
                // A cleared override must not leave the stale marker behind: the next import
                // would otherwise treat the base fill as an override.
                style.base_fill_color = None;
            }
        }
    }
    format
}
/// One `<cx:series>` element: its name, native fill, point overrides, data labels, layout and —
/// for a Pareto — the `paretoLine` pair mirrored beside it.
fn series_xml(wb: &Workbook, si: usize, ch: &Chart, i: usize, layout: &str, pareto: bool, names: &mut Vec<String>) -> String {
    // Excel stores one clusteredColumn series per value column and a paretoLine for each,
    // hiding every column after the first. Opening a Pareto made from two value columns in
    // Excel 365 and saving it keeps that shape (observed 2026-10-18); the hidden series are
    // part of Excel's own file, so they stay here too.
    let ser = &ch.series[i];
    let mut s = String::new();
    // Excel shows the first Pareto series and hides the rest.
    let hidden = if pareto && i > 0 { " hidden=\"1\"" } else { "" };
    let _ = write!(s, "<cx:series layoutId=\"{layout}\" uniqueId=\"{{00000000-0000-0000-0000-{:08X}{i:04X}}}\"{hidden}>", ch.id);
    if let Some(n) = &ser.name {
        s.push_str(&tx_xml(n, wb, si, names));
    }
    // Fills are written out: they don't come from the style part. Waterfall decreases and
    // treemap/sunburst boxes get their own colours.
    let automatic = wb.theme.series_color(i);
    let color = ser.color.as_ref().and_then(|c| srgb(c, &wb.theme)).unwrap_or_else(|| automatic_fill_xml(&wb.theme, i));
    let custom_style = ch.format.series.get(&i);
    let custom_has_fill = custom_style.is_some_and(|style| style.fill_color.is_some() || style.gradient.is_some() || style.pattern.is_some());
    let custom_effects = custom_style.is_some_and(|style| !style.effects.is_default());
    if custom_has_fill {
        if let Some(style) = custom_style {
            let surface = gridcraft_model::ChartSurface {
                fill: style.fill_color,
                gradient: style.gradient.clone(),
                pattern: style.pattern.clone(),
                effects: style.effects.clone(),
                ..Default::default()
            };
            let mut xml = crate::chart::surface_xml(&surface, "cx");
            // Box-whisker series always carry their outline (`a:ln`), including over a gradient or
            // pattern fill; the chart style part does not inherit one.
            if ch.kind == ChartKind::BoxWhisker && !xml.contains("<a:ln ") {
                let ln = format!("<a:ln w=\"9525\"><a:solidFill>{color}</a:solidFill></a:ln>");
                // CT_ShapeProperties order: fill, outline, effect list.
                let at = xml.find("<a:effectLst").or_else(|| xml.find("</cx:spPr>")).unwrap_or(xml.len());
                xml.insert_str(at, &ln);
            }
            s.push_str(&xml);
        }
    } else if custom_effects {
        // An effects-only series format keeps the normal series fill and adds the effect list to
        // the same spPr instead of emitting an effect-only surface.
        if let Some(style) = custom_style {
            let mut xml = fill_xml(&color, ch.kind == ChartKind::BoxWhisker);
            // The glow and shadow follow the series' own colour when they do not name one;
            // `Color::Auto` resolves to no colour, so it shares the series fill's palette colour.
            let fallback = ser.color.and_then(|c| c.resolve(&wb.theme)).map_or(automatic, |c| [c[0], c[1], c[2], 255]);
            let fx = crate::chart::effects_xml(&style.effects, Some(fallback));
            if !fx.is_empty() {
                xml = xml.replace("</cx:spPr>", &format!("{fx}</cx:spPr>"));
            }
            s.push_str(&xml);
        }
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
        ChartKind::Treemap | ChartKind::Sunburst
            if ser.color.is_none() && ch.format.series.get(&i).is_none_or(|style| style.fill_color.is_none() && style.points.is_empty()) =>
        {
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
    s
}

/// The `plotArea`'s axes: gap, titles and gridlines on the category and value axes, the
/// plot-area surface, and Pareto's fixed percentage axis.
fn axes_xml(ch: &Chart, pareto: bool) -> String {
    let mut s = String::new();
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
    if pareto {
        s.push_str("<cx:axis id=\"2\"><cx:valScaling max=\"1\" min=\"0\"/><cx:units unit=\"percentage\"/><cx:tickLabels/></cx:axis>");
    }
    // `CT_PlotArea` requires every `cx:axis` before the plot-area surface.
    s.push_str(&crate::chart::surface_xml(&ch.format.plot_area, "cx"));
    s.push_str("</cx:plotArea>");
    s
}

/// The `<cx:legend>` element, empty when the chart has no legend.
fn legend_xml(ch: &Chart) -> String {
    let mut s = String::new();
    let pos = match ch.legend {
        LegendPos::None => None,
        LegendPos::Bottom => Some("b"),
        LegendPos::Top => Some("t"),
        LegendPos::Left => Some("l"),
        LegendPos::Right => Some("r"),
    };
    if let Some(p) = pos {
        let surface = crate::chart::surface_xml(&ch.format.legend, "cx");
        if surface.is_empty() {
            let _ = write!(s, "<cx:legend pos=\"{p}\" align=\"ctr\" overlay=\"{}\"/>", u8::from(ch.format.legend_overlay));
        } else {
            let _ = write!(s, "<cx:legend pos=\"{p}\" align=\"ctr\" overlay=\"{}\">{surface}</cx:legend>", u8::from(ch.format.legend_overlay));
        }
    }
    s
}

/// Chartex part XML for a model chart on sheet `si`. The references it uses are appended to
/// `names` (see [`NAME_PREFIX`]).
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
    for i in 0..ch.series.len() {
        s.push_str(&series_xml(wb, si, ch, i, layout, pareto, names));
    }
    s.push_str("</cx:plotAreaRegion>");
    s.push_str(&axes_xml(ch, pareto));
    s.push_str(&legend_xml(ch));
    s.push_str("</cx:chart>");
    // A white chart area with a light border, like other charts.
    if ch.format.chart_area == Default::default() {
        let _ = write!(
            s,
            "<cx:spPr><a:solidFill><a:schemeClr val=\"bg1\"/></a:solidFill><a:ln w=\"9525\"><a:solidFill>{GREY}</a:solidFill></a:ln></cx:spPr>"
        );
    } else {
        let mut chart_area = ch.format.chart_area.clone();
        if chart_area.fill.is_none() {
            chart_area.fill = Some([255, 255, 255, 255]);
        }
        s.push_str(&crate::chart::surface_xml(&chart_area, "cx"));
    }
    s.push_str(&crate::chart::format_extension(&stored_format(ch), "cx"));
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
    if let Some(options) = options {
        if let Some(number_format) = options.number_format.as_deref().filter(|format| !format.is_empty()) {
            let _ = write!(s, "<cx:numFmt formatCode=\"{}\" sourceLinked=\"0\"/>", esc_attr(number_format));
        }
        s.push_str(&crate::chart::surface_xml(&options.fill, "cx"));
    }
    // Write the effective label style — chart-wide role, the data-label role and its options
    // merged as the renderer resolves it — so an inherited font or weight reaches Excel even when
    // the local label role only overrides the size. Import reconciles against the same inherited
    // effective style, keeping chart-wide values on the chart role instead of localising them.
    let merged = ch.format.data_label_style();
    if crate::chart::text_has_props(&merged) {
        s.push_str(&crate::chart::text_txpr(Some(&merged), "cx"));
    }
    let (series_name, category_name, value) =
        options.map(|options| (options.show_series_name, options.show_category_name, options.show_value)).unwrap_or((false, false, true));
    let _ = write!(
        s,
        "<cx:visibility seriesName=\"{}\" categoryName=\"{}\" value=\"{}\"/>",
        u8::from(series_name),
        u8::from(category_name),
        u8::from(value)
    );
    if let Some(separator) = options.and_then(|options| options.separator.as_deref()) {
        let _ = write!(s, "<cx:separator>{}</cx:separator>", esc(separator));
    }
    s.push_str("</cx:dataLabels>");
    s
}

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

    #[test]
    fn chart_wide_text_inheritance_reaches_native_data_labels() {
        let mut ch = Chart {
            id: 1,
            kind: ChartKind::Funnel,
            anchor: Default::default(),
            title: None,
            series: vec![Series { values: "{1,2}".into(), ..Default::default() }],
            legend: LegendPos::None,
            data_labels: true,
            data_table: None,
            gridlines: true,
            style: 2,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            format: gridcraft_model::ChartFormat::default(),
        };
        ch.format.text.insert("chart".into(), gridcraft_model::ChartTextFormat { name: Some("Courier New".into()), ..Default::default() });
        ch.format.text.insert("data_labels".into(), gridcraft_model::ChartTextFormat { size: Some(18.0), ..Default::default() });
        let xml = write_chartex(&Workbook::default(), 0, &ch, &mut Vec::new());
        let labels = xml.split("<cx:dataLabels").nth(1).expect("native data labels");
        assert!(labels.contains("typeface=\"Courier New\""), "the inherited chart font reaches Excel: {labels}");
        assert!(labels.contains("sz=\"1800\""), "the local 18 pt size is written: {labels}");
        let back = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert_eq!(back.format.text.get("chart").and_then(|t| t.name.as_deref()), Some("Courier New"), "the font stays chart-wide");
        assert_eq!(back.format.text.get("data_labels").and_then(|t| t.size), Some(18.0), "the size stays local");
        assert_eq!(back.format.data_label_style().name.as_deref(), Some("Courier New"));
        assert_eq!(back.format.data_label_style().size, Some(18.0));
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
    #[test]
    fn a_hidden_chartex_gridline_keeps_its_stored_colour() {
        let mut ch = Chart {
            id: 1,
            kind: ChartKind::Histogram,
            anchor: Default::default(),
            title: None,
            series: vec![gridcraft_model::Series { values: "{1,2,3}".into(), ..Default::default() }],
            legend: LegendPos::None,
            data_labels: false,
            data_table: None,
            gridlines: true,
            style: 2,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            format: gridcraft_model::ChartFormat {
                vertical_gridlines: true,
                vertical_gridline: gridcraft_model::ChartStroke { color: Some([0, 0, 255, 255]), width: Some(0.0) },
                ..Default::default()
            },
        };
        for _ in 0..2 {
            let xml = write_chartex(&Workbook::default(), 0, &ch, &mut Vec::new());
            assert!(xml.contains("<a:noFill/>"), "a zero-width gridline hides its stroke: {xml}");
            ch = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
            assert_eq!(ch.format.vertical_gridline.color, Some([0, 0, 255, 255]), "the blue colour survives a hidden stroke");
            assert_eq!(ch.format.vertical_gridline.width, Some(0.0));
        }
    }

    #[test]
    fn a_hidden_chartex_gridline_keeps_an_explicit_default_grey() {
        let mut ch = Chart {
            id: 1,
            kind: ChartKind::Histogram,
            anchor: Default::default(),
            title: None,
            series: vec![gridcraft_model::Series { values: "{1,2,3}".into(), ..Default::default() }],
            legend: LegendPos::None,
            data_labels: false,
            data_table: None,
            gridlines: true,
            style: 2,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            format: gridcraft_model::ChartFormat {
                vertical_gridlines: true,
                vertical_gridline: gridcraft_model::ChartStroke { color: Some([191, 191, 191, 255]), width: Some(0.0) },
                ..Default::default()
            },
        };
        let xml = write_chartex(&Workbook::default(), 0, &ch, &mut Vec::new());
        assert!(xml.contains("<a:noFill/>"), "a zero-width gridline hides its stroke: {xml}");
        ch = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert_eq!(ch.format.vertical_gridline.color, Some([191, 191, 191, 255]), "the explicit default grey survives a hidden stroke");
        assert_eq!(ch.format.vertical_gridline.width, Some(0.0));

        let native = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"/></cx:plotAreaRegion><cx:axis id="0"><cx:catScaling/><cx:majorGridlines><cx:spPr><a:ln w="9525"><a:solidFill><a:srgbClr val="BFBFBF"/></a:solidFill></a:ln></cx:spPr></cx:majorGridlines></cx:axis></cx:plotArea></cx:chart></cx:chartSpace>"#;
        let chart = read_chartex(&crate::xml::parse(native.as_bytes()).unwrap()).unwrap();
        assert_eq!(chart.format.vertical_gridline.color, None, "a visible native automatic grey stays automatic");
    }

    /// The plot area's own children after its series region (the series carry their own `cx:spPr`).
    fn plot_area_axes(xml: &str) -> &str {
        let start = xml.find("<cx:plotArea>").expect("plot area");
        let end = xml[start..].find("</cx:plotArea>").map(|offset| start + offset).expect("plot area end");
        let region_end =
            xml[start..end].find("</cx:plotAreaRegion>").map(|offset| start + offset + "</cx:plotAreaRegion>".len()).expect("plot area region end");
        &xml[region_end..end]
    }

    #[test]
    fn pareto_writes_the_percentage_axis_before_the_plot_area_surface() {
        let mut ch = Chart {
            id: 1,
            kind: ChartKind::Pareto,
            anchor: Default::default(),
            title: None,
            series: vec![gridcraft_model::Series { values: "{1,2,3}".into(), ..Default::default() }],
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
            format: gridcraft_model::ChartFormat {
                plot_area: gridcraft_model::ChartSurface { fill: Some([255, 0, 0, 255]), ..Default::default() },
                ..Default::default()
            },
        };
        let xml = write_chartex(&Workbook::default(), 0, &ch, &mut Vec::new());
        let plot_area = plot_area_axes(&xml);
        let axis = plot_area.find("<cx:axis id=\"2\">").expect("percentage axis");
        let surface = plot_area.find("<cx:spPr>").expect("plot area surface");
        assert!(axis < surface, "cx:axis must precede cx:spPr: {plot_area}");

        ch.format.plot_area = Default::default();
        let xml = write_chartex(&Workbook::default(), 0, &ch, &mut Vec::new());
        assert!(!plot_area_axes(&xml).contains("<cx:spPr>"), "no custom plot-area surface omits cx:spPr");
    }

    /// A cleared override must not leave the stale base-colour marker behind: the next import
    /// would otherwise treat the base fill as an override.
    #[test]
    fn clearing_a_chartex_fill_override_drops_the_base_marker() {
        let mut ch = Chart {
            id: 1,
            kind: ChartKind::Treemap,
            anchor: Default::default(),
            title: None,
            series: vec![gridcraft_model::Series {
                values: "{1,2}".into(),
                color: Some(gridcraft_model::Color::Rgb(0x0000FF)),
                ..Default::default()
            }],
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
            format: gridcraft_model::ChartFormat {
                series: [(0, gridcraft_model::ChartSeriesFormat { fill_color: Some([255, 0, 0, 255]), ..Default::default() })].into_iter().collect(),
                ..Default::default()
            },
        };
        let xml = write_chartex(&Workbook::default(), 0, &ch, &mut Vec::new());
        assert!(xml.contains("base_fill_color"), "the base colour is recorded with the override: {xml}");
        ch.format.series.get_mut(&0).unwrap().fill_color = None;
        let xml = write_chartex(&Workbook::default(), 0, &ch, &mut Vec::new());
        assert!(!xml.contains("base_fill_color"), "a cleared override leaves no stale marker: {xml}");
        let round = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert_eq!(round.series[0].color, Some(gridcraft_model::Color::Rgb(0x0000FF)));
        assert!(round.format.series.get(&0).and_then(|style| style.fill_color).is_none());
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

    #[test]
    fn chartex_import_drops_extension_picture_fills_regeneration_cannot_write() {
        let fill = gridcraft_model::ChartPictureFill { data: std::sync::Arc::new(vec![1, 2, 3, 4]), mime: "image/png".into(), ..Default::default() };
        let mut format = gridcraft_model::ChartFormat::default();
        format.chart_area.picture = Some(fill.clone());
        format.legend.picture = Some(fill.clone());
        format.text.insert("title".into(), gridcraft_model::ChartTextFormat { picture: Some(fill.clone()), ..Default::default() });
        format.series.insert(0, gridcraft_model::ChartSeriesFormat { picture: Some(fill), ..Default::default() });
        let json = serde_json::to_string(&format).unwrap();
        let xml = format!(
            r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"/></cx:plotAreaRegion></cx:plotArea></cx:chart><cx:extLst><cx:ext uri="{{CE01AC23-6FC7-453A-BE98-475249444346}}"><gc:format xmlns:gc="urn:gridcraft:chart-format:1">{json}</gc:format></cx:ext></cx:extLst></cx:chartSpace>"#
        );
        let root = crate::xml::parse(xml.as_bytes()).unwrap();
        let chart = read_chartex(&root).expect("chartex chart");
        assert!(chart.format.chart_area.picture.is_none(), "chart-area picture is dropped on ChartEx import");
        assert!(chart.format.legend.picture.is_none(), "legend picture is dropped on ChartEx import");
        assert!(chart.format.text.values().all(|role| role.picture.is_none()), "text pictures are dropped on ChartEx import");
        assert!(chart.format.series.values().all(|style| style.picture.is_none()), "series pictures are dropped on ChartEx import");
    }

    fn box_whisker_chart() -> Chart {
        Chart {
            id: 1,
            kind: ChartKind::BoxWhisker,
            anchor: Default::default(),
            title: None,
            series: vec![Series { values: "{1,2,3}".into(), ..Default::default() }],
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
        }
    }

    #[test]
    fn an_unformatted_chartex_series_keeps_its_automatic_accent() {
        let wb = Workbook::default();
        let chart = box_whisker_chart();
        let xml = write_chartex(&wb, 0, &chart, &mut Vec::new());
        let round = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert!(round.series[0].color.is_none(), "the automatic accent stays automatic");
        assert!(
            round.format.series.get(&0).and_then(|style| style.fill_color).is_none(),
            "import does not turn the automatic accent into an explicit fill override: {xml}"
        );
    }

    #[test]
    fn chartex_series_effects_are_written_natively_with_the_series_fill() {
        let wb = Workbook::default();
        let mut chart = box_whisker_chart();
        chart.format.series.insert(
            0,
            gridcraft_model::ChartSeriesFormat {
                effects: gridcraft_model::ChartEffects { blur: Some(gridcraft_model::ChartBlur { radius: 2.0 }), ..Default::default() },
                ..Default::default()
            },
        );
        let xml = write_chartex(&wb, 0, &chart, &mut Vec::new());
        assert!(xml.contains("<a:effectLst>") && xml.contains("<a:blur rad=\"25400\"/>"), "series blur is written natively: {xml}");
        assert!(xml.contains("<a:schemeClr val=\"accent1\"/>") || xml.contains("<a:solidFill>"), "effects-only format keeps the series fill: {xml}");
        let round = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert_eq!(round.format.series[&0].effects.blur.as_ref().map(|blur| blur.radius), Some(2.0));
    }

    #[test]
    fn chartex_series_effect_glow_uses_the_accent_for_an_auto_series_colour() {
        let wb = Workbook::default();
        let mut chart = box_whisker_chart();
        chart.series[0].color = Some(gridcraft_model::Color::Auto);
        chart.format.series.insert(
            0,
            gridcraft_model::ChartSeriesFormat {
                effects: gridcraft_model::ChartEffects {
                    glow: Some(gridcraft_model::ChartGlow { radius: Some(4.0), ..Default::default() }),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let xml = write_chartex(&wb, 0, &chart, &mut Vec::new());
        let accent = gridcraft_model::Color::Theme(4, 0).resolve(&wb.theme).expect("accent1");
        let expected = format!("<a:srgbClr val=\"{:02X}{:02X}{:02X}\"/>", accent[0], accent[1], accent[2]);
        let glow = xml.split("<a:glow").nth(1).and_then(|rest| rest.split("</a:glow>").next()).expect("glow");
        assert!(glow.contains(&expected), "an automatic series colour glow follows the accent: {glow}");
    }

    #[test]
    fn chartex_series_effect_glow_follows_the_tinted_series_palette_past_six() {
        let wb = Workbook::default();
        let mut chart = box_whisker_chart();
        chart.series = (0..7).map(|_| Series { values: "{1,2,3}".into(), ..Default::default() }).collect();
        chart.series[6].color = Some(gridcraft_model::Color::Auto);
        chart.format.series.insert(
            6,
            gridcraft_model::ChartSeriesFormat {
                effects: gridcraft_model::ChartEffects {
                    glow: Some(gridcraft_model::ChartGlow { radius: Some(4.0), ..Default::default() }),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let xml = write_chartex(&wb, 0, &chart, &mut Vec::new());
        let rgb = wb.theme.series_color(6);
        let expected = format!("<a:srgbClr val=\"{:02X}{:02X}{:02X}\"/>", rgb[0], rgb[1], rgb[2]);
        let series = xml.split("<cx:series").nth(7).expect("series index 6");
        assert!(
            series.contains(r#"<a:solidFill><a:schemeClr val="accent1"><a:lumMod val="60000"/><a:lumOff val="40000"/></a:schemeClr></a:solidFill>"#),
            "series index 6 fill uses the theme accent with the cycle luminance transform: {series}"
        );
        let glow = series.split("<a:glow").nth(1).and_then(|rest| rest.split("</a:glow>").next()).expect("glow");
        assert!(glow.contains(&expected), "series index 6 glow uses the tinted accent: {glow}");
        let round = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert_eq!(round.series.len(), 7);
        assert!(round.series[6].color.is_none(), "the tinted automatic fill stays automatic on reopen");
        assert!(round.format.series.get(&6).and_then(|style| style.fill_color).is_none(), "no spurious fill override on reopen");
    }

    #[test]
    fn chartex_explicit_tinted_theme_colour_matching_palette_survives_reopen() {
        let wb = Workbook::default();
        let palette = wb.theme.series_color(6);
        let expected = gridcraft_model::Color::Rgb((u32::from(palette[0]) << 16) | (u32::from(palette[1]) << 8) | u32::from(palette[2]));
        let mut chart = box_whisker_chart();
        chart.series = (0..7).map(|_| Series { values: "{1,2,3}".into(), ..Default::default() }).collect();
        chart.series[6].color = Some(gridcraft_model::Color::Theme(4, 400));
        let xml = write_chartex(&wb, 0, &chart, &mut Vec::new());
        let round = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert_eq!(round.series[6].color, Some(expected), "the explicit tinted theme colour stays explicit: {xml}");
        assert!(round.format.series.get(&6).and_then(|style| style.fill_color).is_none(), "no fill override on reopen");
    }

    #[test]
    fn chartex_native_series_effect_edits_are_imported() {
        let wb = Workbook::default();
        let mut chart = box_whisker_chart();
        chart.format.series.insert(
            0,
            gridcraft_model::ChartSeriesFormat {
                effects: gridcraft_model::ChartEffects { blur: Some(gridcraft_model::ChartBlur { radius: 2.0 }), ..Default::default() },
                ..Default::default()
            },
        );
        let xml = write_chartex(&wb, 0, &chart, &mut Vec::new());
        assert!(xml.contains(r#"<a:blur rad="25400"/>"#), "{xml}");
        let edited = xml.replace(r#"<a:blur rad="25400"/>"#, r#"<a:blur rad="50800"/>"#);
        let round = read_chartex(&crate::xml::parse(edited.as_bytes()).unwrap()).unwrap();
        assert_eq!(round.format.series[&0].effects.blur.as_ref().map(|blur| blur.radius), Some(4.0), "native effect edit imports");
        let cleared = xml.replace(r#"<a:blur rad="25400"/>"#, "");
        let round = read_chartex(&crate::xml::parse(cleared.as_bytes()).unwrap()).unwrap();
        assert!(round.format.series.get(&0).is_none_or(|style| style.effects.is_default()), "an empty native effect list clears the stored effect");
    }

    #[test]
    fn chartex_hidden_series_before_visible_does_not_shift_native_fills() {
        let xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><cx:chartData><cx:data id="0"><cx:numDim type="val"><cx:f>Sheet1!$A$1:$A$2</cx:f></cx:numDim></cx:data><cx:data id="1"><cx:numDim type="val"><cx:f>Sheet1!$B$1:$B$2</cx:f></cx:numDim></cx:data></cx:chartData><cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker" hidden="1"><cx:spPr><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></cx:spPr><cx:dataId val="0"/></cx:series><cx:series layoutId="boxWhisker"><cx:spPr><a:solidFill><a:srgbClr val="0000FF"/></a:solidFill></cx:spPr><cx:dataId val="1"/></cx:series></cx:plotAreaRegion></cx:plotArea></cx:chart></cx:chartSpace>"#;
        let chart = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).expect("chartex chart");
        assert_eq!(chart.series.len(), 1, "the hidden series is dropped from the model");
        assert_eq!(chart.series[0].color, Some(gridcraft_model::Color::Rgb(0x0000FF)), "the visible series keeps its own fill");
        assert!(chart.format.series.values().all(|style| style.fill_color.is_none()), "the hidden fill is not paired with the visible series");
    }

    #[test]
    fn chartex_explicit_palette_rgb_survives_reopen() {
        let wb = Workbook::default();
        let [r, g, b, _] = wb.theme.series_color(0);
        let mut chart = box_whisker_chart();
        chart.series[0].color = Some(gridcraft_model::Color::Rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)));
        let xml = write_chartex(&wb, 0, &chart, &mut Vec::new());
        let round = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert_eq!(round.series[0].color, chart.series[0].color, "an explicit palette RGB stays explicit on reopen: {xml}");
        assert!(round.format.series.get(&0).and_then(|style| style.fill_color).is_none(), "the explicit base creates no fill override");
    }

    #[test]
    fn chartex_explicit_palette_rgb_survives_reopen_for_hidden_pareto_series() {
        let wb = Workbook::default();
        let [r0, g0, b0, _] = wb.theme.series_color(0);
        let [r1, g1, b1, _] = wb.theme.series_color(1);
        let mut chart = box_whisker_chart();
        chart.kind = ChartKind::Pareto;
        chart.series = vec![
            Series {
                color: Some(gridcraft_model::Color::Rgb((u32::from(r0) << 16) | (u32::from(g0) << 8) | u32::from(b0))),
                values: "{1,2,3}".into(),
                ..Default::default()
            },
            Series {
                color: Some(gridcraft_model::Color::Rgb((u32::from(r1) << 16) | (u32::from(g1) << 8) | u32::from(b1))),
                values: "{1,2,3}".into(),
                ..Default::default()
            },
        ];
        let xml = write_chartex(&wb, 0, &chart, &mut Vec::new());
        assert!(xml.contains("hidden=\"1\""), "{xml}");
        let round = read_chartex(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
        assert_eq!(round.series.len(), 2);
        assert_eq!(round.series[0].color, chart.series[0].color, "visible explicit palette RGB stays explicit: {xml}");
        assert_eq!(round.series[1].color, chart.series[1].color, "hidden Pareto explicit palette RGB stays explicit: {xml}");
        assert!(round.format.series.values().all(|style| style.fill_color.is_none()), "no fill overrides appear on reopen");
    }

    #[test]
    fn box_whisker_custom_fill_effects_keep_the_outline_before_the_effect_list() {
        let wb = Workbook::default();
        let mut chart = box_whisker_chart();
        chart.format.series.insert(
            0,
            gridcraft_model::ChartSeriesFormat {
                fill_color: Some([10, 20, 30, 255]),
                effects: gridcraft_model::ChartEffects { blur: Some(gridcraft_model::ChartBlur { radius: 2.0 }), ..Default::default() },
                ..Default::default()
            },
        );
        let xml = write_chartex(&wb, 0, &chart, &mut Vec::new());
        let sp = xml.split("<cx:spPr>").nth(1).and_then(|rest| rest.split("</cx:spPr>").next()).expect("series spPr");
        let ln = sp.find("<a:ln").expect("BoxWhisker outline");
        let fx = sp.find("<a:effectLst").expect("effect list");
        assert!(ln < fx, "the outline precedes the effect list: {sp}");
        assert!(sp.contains("<a:blur rad=\"25400\"/>"), "the effect list is kept: {sp}");
    }
}
