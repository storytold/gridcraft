//! DrawingML charts (`xl/charts/chartN.xml`): reading the common 2-D/3-D chart groups into the
//! model, and writing model charts (with cached series values) from scratch.

use std::collections::HashMap;
use std::fmt::Write as _;

use craft_drawingml::chart::{Chart as DmlChart, ChartType, Trendline as DmlTrendline, TrendlineType};
use craft_drawingml::color::SchemeSlot;
use craft_drawingml::style::{ColorBase, ColorRef as DmlColor, Fill as DmlFill};
use gridcraft_core::{CellRef, RangeRef, Value, category_levels};
use gridcraft_formula::Expr;
use gridcraft_model::{
    Chart, ChartAxis, ChartDataTable, ChartKind, Color, LegendPos, LineDash, Marker, MarkerSymbol, Series, TimeUnit, Trendline, TrendlineKind,
    Workbook,
};

use crate::drawing::{dml_color, srgb};
use crate::xml::{El, esc, esc_attr, num};

// ---------------------------------------------------------------- reading

pub(crate) fn to_craft_el(e: &El) -> craft_xml::El {
    let mut out = craft_xml::El::new(e.name.as_str());
    out.attrs = e.attrs.clone();
    for c in &e.children {
        out.children.push(craft_xml::Node::El(to_craft_el(c)));
    }
    if !e.text.is_empty() {
        out.children.push(craft_xml::Node::Text(e.text.clone()));
    }
    out
}

pub(crate) fn map_dml_color(c: &DmlColor) -> Option<Color> {
    match &c.base {
        ColorBase::Rgb { rgb } => Some(Color::Rgb((u32::from(rgb.r) << 16) | (u32::from(rgb.g) << 8) | u32::from(rgb.b))),
        ColorBase::Scheme { slot } => {
            let i = match slot {
                SchemeSlot::Bg1 | SchemeSlot::Lt1 => 0,
                SchemeSlot::Tx1 | SchemeSlot::Dk1 => 1,
                SchemeSlot::Bg2 | SchemeSlot::Lt2 => 2,
                SchemeSlot::Tx2 | SchemeSlot::Dk2 => 3,
                SchemeSlot::Accent1 => 4,
                SchemeSlot::Accent2 => 5,
                SchemeSlot::Accent3 => 6,
                SchemeSlot::Accent4 => 7,
                SchemeSlot::Accent5 => 8,
                SchemeSlot::Accent6 => 9,
                SchemeSlot::Hlink => 10,
                SchemeSlot::FolHlink => 11,
                SchemeSlot::PhClr => return None,
            };
            Some(Color::Theme(i, 0))
        }
        ColorBase::System { last, .. } => Some(Color::Rgb((u32::from(last.r) << 16) | (u32::from(last.g) << 8) | u32::from(last.b))),
        ColorBase::Preset { .. } => None,
    }
}

/// Whether a line group draws markers: the group's `c:marker` is on (or missing) and not every
/// series hides its marker.
fn line_group_markers(g: &El) -> bool {
    let group_markers = g.child_val("marker").is_none_or(|v| v == "1" || v == "true");
    let all_none = g.kids("ser").all(|s| s.path(&["marker", "symbol"]).and_then(|m| m.attr("val")) == Some("none"));
    group_markers && !(all_none && g.kids("ser").next().is_some())
}

fn map_chart_type(k: ChartType, plot: Option<&El>) -> ChartKind {
    let line_groups = || plot.into_iter().flat_map(|p| p.kids("lineChart").chain(p.kids("line3DChart")));
    match k {
        ChartType::Column => ChartKind::ColumnClustered,
        ChartType::StackedColumn => ChartKind::ColumnStacked,
        ChartType::PercentColumn => ChartKind::ColumnStacked100,
        ChartType::Bar => ChartKind::BarClustered,
        ChartType::StackedBar => ChartKind::BarStacked,
        ChartType::PercentBar => ChartKind::BarStacked100,
        ChartType::Line => {
            let markers = line_groups().filter(|g| !matches!(g.child_val("grouping"), Some("stacked" | "percentStacked"))).any(line_group_markers);
            if markers { ChartKind::LineMarkers } else { ChartKind::Line }
        }
        ChartType::LineMarkers => ChartKind::LineMarkers,
        // `percentStacked` and `stacked` line groups both read as stacked lines; the grouping
        // tells them apart.
        ChartType::StackedLine => {
            let pct: Vec<&El> = line_groups().filter(|g| g.child_val("grouping") == Some("percentStacked")).collect();
            if pct.is_empty() {
                ChartKind::LineStacked
            } else if pct.iter().any(|g| line_group_markers(g)) {
                ChartKind::LineStacked100Markers
            } else {
                ChartKind::LineStacked100
            }
        }
        ChartType::Area => ChartKind::Area,
        ChartType::StackedArea => {
            let pct = plot
                .into_iter()
                .flat_map(|p| p.kids("areaChart").chain(p.kids("area3DChart")))
                .any(|g| g.child_val("grouping") == Some("percentStacked"));
            if pct { ChartKind::AreaStacked100 } else { ChartKind::AreaStacked }
        }
        ChartType::Pie => ChartKind::Pie,
        ChartType::Doughnut => ChartKind::Doughnut,
        ChartType::Scatter => {
            let marker_only = plot.and_then(|p| p.child("scatterChart")).is_some_and(|g| {
                let no_lines = g.kids("ser").all(|s| s.path(&["spPr", "ln"]).is_some_and(|l| l.child("noFill").is_some()));
                g.child_val("scatterStyle") == Some("marker") || (no_lines && g.kids("ser").next().is_some())
            });
            if marker_only { ChartKind::Scatter } else { ChartKind::ScatterLines }
        }
        ChartType::Bubble => ChartKind::Bubble,
        ChartType::Radar | ChartType::FilledRadar => ChartKind::Radar,
        ChartType::Stock => ChartKind::Stock,
        ChartType::Combo => ChartKind::Combo,
        _ => ChartKind::ColumnClustered,
    }
}

fn map_trendline(t: &DmlTrendline, el: Option<&El>) -> Trendline {
    let kind = match t.kind {
        TrendlineType::Linear => TrendlineKind::Linear,
        TrendlineType::Exp => TrendlineKind::Exponential,
        TrendlineType::Log => TrendlineKind::Logarithmic,
        TrendlineType::Power => TrendlineKind::Power,
        TrendlineType::Poly => TrendlineKind::Polynomial(t.order.unwrap_or(2).clamp(2, 6) as u8),
        TrendlineType::MovingAvg => TrendlineKind::MovingAverage(t.period.unwrap_or(2).clamp(2, 255)),
    };
    let ln = el.and_then(|e| e.path(&["spPr", "ln"]));
    let forecast = |name: &str, dml: Option<f64>| {
        Trendline::clamp_forecast(el.and_then(|e| e.child(name)).and_then(|c| c.attr_f64("val")).or(dml).unwrap_or(0.0))
    };
    Trendline {
        kind,
        name: t.name.clone(),
        forward: forecast("forward", t.forward),
        backward: forecast("backward", t.backward),
        intercept: t.intercept,
        display_equation: el.and_then(|e| e.child("dispEq")).map_or(t.disp_eq, |c| c.flag("val", true)),
        display_r_squared: el.and_then(|e| e.child("dispRSqr")).map_or(t.disp_r_sqr, |c| c.flag("val", true)),
        color: ln.and_then(|l| l.child("solidFill")).and_then(dml_color),
        width: ln.and_then(|l| l.attr_f64("w")).map(|w| (w / EMU_PER_PT) as f32).filter(|w| w.is_finite() && *w >= 0.0),
        dash: ln.and_then(|l| l.child("prstDash")).and_then(|d| d.attr("val")).and_then(|v| DASHES.iter().find(|(_, n)| *n == v).map(|(d, _)| *d)),
    }
}

const MAX_CHART_CACHED_POINTS: usize = 16_777_216;

pub(crate) struct ChartReadBudget {
    remaining: usize,
    pub(crate) exceeded: bool,
    pub(crate) picture_markers_dropped: bool,
}

impl ChartReadBudget {
    pub(crate) fn new() -> Self {
        Self { remaining: MAX_CHART_CACHED_POINTS, exceeded: false, picture_markers_dropped: false }
    }
}

/// Excel's maximum worksheet row count bounds cache expansion while preserving declared trailing gaps.
const MAX_CACHED_POINTS: usize = gridcraft_core::MAX_ROWS as usize;

/// The points of a cache or literal (`c` holds `ptCount`, `pts` the `<c:pt>`s), by index; missing
/// points are `None`. Points without a valid `idx` (schema-invalid, but some writers omit it) go
/// in document order. A missing, unreadable or too small `ptCount` gives way to the points present.
///
/// The workbook-wide budget is checked before allocation. If the requested count would exceed the
/// remaining budget, all present points are retained when they fit; only trailing gaps are
/// clamped. If present points extend past the remaining budget, points beyond that boundary are
/// dropped as well, and the caller is warned.
fn read_points<'a>(c: &El, pts: &'a El, budget: &mut ChartReadBudget) -> Option<Vec<Option<&'a str>>> {
    let at = |i: usize, p: &El| p.attr("idx").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(i);
    let placed = || pts.kids("pt").enumerate().map(|(i, p)| (at(i, p), p)).filter(|(i, _)| *i < MAX_CACHED_POINTS);
    let highest = placed().map(|(i, _)| i + 1).max().unwrap_or(0);
    let requested =
        c.child_val("ptCount").and_then(|v| v.trim().parse::<usize>().ok()).map(|n| n.min(MAX_CACHED_POINTS).max(highest)).unwrap_or(highest);
    let count = if requested <= budget.remaining {
        requested
    } else {
        budget.exceeded = true;
        if highest <= budget.remaining { highest } else { budget.remaining }
    };
    budget.remaining = budget.remaining.saturating_sub(count);
    if count == 0 {
        return None;
    }
    let mut vals = vec![None; count];
    for (i, p) in placed() {
        if let (Some(slot), Some(v)) = (vals.get_mut(i), p.child("v")) {
            *slot = Some(v.text.as_str());
        }
    }
    Some(vals)
}

/// Points as an array constant. Missing points become `#N/A` (numbers) or `""` (text) so
/// positions line up.
fn literal<S: AsRef<str>>(points: &[Option<S>], numeric: bool) -> String {
    let items: Vec<String> = points
        .iter()
        .map(|v| match (v.as_ref().map(AsRef::as_ref), numeric) {
            (Some(t), true) => t.trim().parse::<f64>().ok().filter(|n| n.is_finite()).map_or_else(|| "#N/A".to_string(), num),
            (None, true) => "#N/A".to_string(),
            (Some(t), false) => format!("\"{}\"", t.replace('"', "\"\"")),
            (None, false) => "\"\"".to_string(),
        })
        .collect();
    format!("{{{}}}", items.join(","))
}

/// The points cached under a PivotChart series reference.
#[derive(Clone, Debug)]
struct CachedPoints {
    points: Vec<Option<String>>,
    numeric: bool,
    /// A `multiLvlStrRef` of more than one level: one column (or row) of cells per level, the
    /// innermost last. The cache holds the innermost level.
    multi_level: bool,
}

/// What a PivotChart series saved with its references, plotted when the referenced cells don't
/// hold it (see [`plot_cached`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct PivotSeriesCache {
    name: Option<String>,
    categories: Option<CachedPoints>,
    values: Option<CachedPoints>,
    /// The values' `numCache` format code.
    number_format: Option<String>,
}

/// `numCache`, `strCache`, or the innermost level of a `multiLvlStrCache`, under `cat` or `val`.
fn cached_points(e: Option<&El>, budget: &mut ChartReadBudget) -> Option<CachedPoints> {
    let e = e?;
    let owned = |p: Vec<Option<&str>>| p.into_iter().map(|v| v.map(str::to_string)).collect();
    if let Some(c) = e.path(&["numRef", "numCache"]) {
        Some(CachedPoints { points: owned(read_points(c, c, budget)?), numeric: true, multi_level: false })
    } else if let Some(c) = e.path(&["strRef", "strCache"]) {
        Some(CachedPoints { points: owned(read_points(c, c, budget)?), numeric: false, multi_level: false })
    } else {
        let c = e.path(&["multiLvlStrRef", "multiLvlStrCache"])?;
        let multi_level = c.kids("lvl").nth(1).is_some();
        Some(CachedPoints { points: owned(read_points(c, c.child("lvl")?, budget)?), numeric: false, multi_level })
    }
}

fn pivot_series_cache(s: &El, budget: &mut ChartReadBudget) -> PivotSeriesCache {
    PivotSeriesCache {
        name: s.path(&["tx", "strRef", "strCache", "pt", "v"]).map(|v| v.text.clone()),
        categories: cached_points(s.child("cat"), budget),
        values: cached_points(s.child("val"), budget),
        number_format: s
            .path(&["val", "numRef", "numCache", "formatCode"])
            .map(|c| c.text.trim())
            .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("General"))
            .map(str::to_string),
    }
}

/// Whether a cell shows the cached point: numbers within rounding, text as is. A number cache
/// leaves out cells that hold no number.
fn point_matches(v: &Value, p: Option<&str>, numeric: bool) -> bool {
    match (v, p) {
        (Value::Number(n), Some(t)) => t.trim().parse::<f64>().is_ok_and(|c| c == *n || (c - n).abs() <= 1e-9 * c.abs().max(n.abs())),
        (Value::Number(_), None) => false,
        (_, None) => numeric || v.is_empty(),
        (_, Some(_)) if numeric => false,
        (Value::Text(s), Some(t)) => **s == *t,
        (Value::Bool(b), Some(t)) => t.eq_ignore_ascii_case(if *b { "TRUE" } else { "FALSE" }),
        (Value::Error(e), Some(t)) => e.as_str() == t,
        (Value::Empty, Some(t)) => t.is_empty(),
        (Value::Array(_), Some(_)) => false,
    }
}

/// Whether the cells a series formula refers to (on sheet `home` when unqualified) hold the
/// cached points, one cell per point. Of a multi-level block, the innermost level is compared.
fn live_matches(wb: &Workbook, home: usize, f: &str, p: &CachedPoints) -> bool {
    let Some(refs) = wb.reference_areas(home, f) else { return false };
    let mut areas = Vec::with_capacity(refs.len());
    for (si, range) in refs {
        let Some(sheet) = wb.sheet(si) else { return false };
        areas.push((sheet, range));
    }
    let n = p.points.len();
    if p.multi_level {
        // The last column of a block with a row per point, or the last row of one with a
        // column per point.
        let [(sheet, r)] = areas[..] else { return false };
        let leaf = if r.height() as usize == n {
            RangeRef::new(CellRef::new(r.start.row, r.end.col), r.end)
        } else if r.width() as usize == n {
            RangeRef::new(CellRef::new(r.end.row, r.start.col), r.end)
        } else {
            return false;
        };
        areas = vec![(sheet, leaf)];
    }
    if areas.iter().try_fold(0u64, |t, (_, r)| t.checked_add(r.count())) != Some(n as u64) {
        return false;
    }
    areas.iter().flat_map(|(sheet, r)| r.iter().map(|c| sheet.value(c))).zip(&p.points).all(|(v, pt)| point_matches(&v, pt.as_deref(), p.numeric))
}

/// A PivotChart's `<c:f>` formulas only approximate its PivotTable: often just the table's corner
/// cell, or a block that takes in the grand total row. Excel draws the chart from the PivotTable,
/// and the cached points are what it shows. When the cells a series' categories or values refer
/// to (on sheet `si`) don't hold their cached points, the series plots the cached points (and its
/// cached name) instead; refreshing the PivotTable rebinds the chart to live cells. A live
/// multi-level category block keeps its reference and draws only its innermost level.
pub(crate) fn plot_cached(wb: &Workbook, si: usize, ch: &mut Chart, caches: &[PivotSeriesCache]) {
    for (ser, c) in ch.series.iter_mut().zip(caches) {
        let stale = |f: Option<&str>, p: &&CachedPoints| !f.is_some_and(|f| live_matches(wb, si, f, p));
        let categories = c.categories.as_ref().filter(|p| stale(ser.categories.as_deref(), p)).map(|p| literal(&p.points, p.numeric));
        let values = c.values.as_ref().filter(|p| stale(Some(&ser.values), p)).map(|p| literal(&p.points, p.numeric));
        let name_stale = c.name.as_ref().is_some_and(|name| {
            let cached = CachedPoints { points: vec![Some(name.clone())], numeric: false, multi_level: false };
            !ser.name.as_deref().is_some_and(|f| live_matches(wb, si, f, &cached))
        });
        if categories.is_none() && c.categories.as_ref().is_some_and(|p| p.multi_level) {
            ser.innermost_categories = true;
        }
        if categories.is_none() && values.is_none() && !name_stale {
            continue;
        }
        if categories.is_some() {
            ser.categories = categories;
        }
        if let Some(v) = values {
            ser.values = v;
            ser.number_format.clone_from(&c.number_format);
        }
        if name_stale && let Some(name) = &c.name {
            ser.name = Some(format!("\"{}\"", name.replace('"', "\"\"")));
        }
    }
}

/// [`plot_cached`] for the PivotCharts read from a workbook (by chart id), once every sheet's
/// cells and defined names are in.
pub(crate) fn plot_pivot_caches(wb: &mut Workbook, pending: &[(u32, Vec<PivotSeriesCache>)]) {
    for (id, caches) in pending {
        let at = wb.sheets.iter().enumerate().find_map(|(si, sh)| sh.charts.iter().position(|c| c.id == *id).map(|ci| (si, ci)));
        let Some((si, ci)) = at else { continue };
        let Some(mut ch) = wb.sheet(si).and_then(|sh| sh.charts.get(ci)).cloned() else { continue };
        plot_cached(wb, si, &mut ch, caches);
        if let Some(slot) = wb.sheet_mut(si).and_then(|sh| sh.charts.get_mut(ci)) {
            *slot = ch;
        }
    }
}

fn literal_array(e: Option<&El>, budget: &mut ChartReadBudget) -> Option<String> {
    let e = e?;
    for k in ["numLit", "strLit"] {
        if let Some(l) = e.child(k) {
            return read_points(l, l, budget).map(|p| literal(&p, k == "numLit"));
        }
    }
    None
}

/// A chart reference (`<c:f>`) read from a file → model text. Keep explicit workbook scope.
pub(crate) fn chart_ref_from_file(text: &str) -> String {
    let text = text.trim();
    text.strip_prefix('=').unwrap_or(text).to_string()
}

const DASHES: [(LineDash, &str); 11] = [
    (LineDash::Solid, "solid"),
    (LineDash::Dot, "dot"),
    (LineDash::Dash, "dash"),
    (LineDash::LgDash, "lgDash"),
    (LineDash::DashDot, "dashDot"),
    (LineDash::LgDashDot, "lgDashDot"),
    (LineDash::LgDashDotDot, "lgDashDotDot"),
    (LineDash::SysDash, "sysDash"),
    (LineDash::SysDot, "sysDot"),
    (LineDash::SysDashDot, "sysDashDot"),
    (LineDash::SysDashDotDot, "sysDashDotDot"),
];

const MARKER_SYMBOLS: [(MarkerSymbol, &str); 11] = [
    (MarkerSymbol::Auto, "auto"),
    (MarkerSymbol::Circle, "circle"),
    (MarkerSymbol::Dash, "dash"),
    (MarkerSymbol::Diamond, "diamond"),
    (MarkerSymbol::Dot, "dot"),
    (MarkerSymbol::None, "none"),
    (MarkerSymbol::Plus, "plus"),
    (MarkerSymbol::Square, "square"),
    (MarkerSymbol::Star, "star"),
    (MarkerSymbol::Triangle, "triangle"),
    (MarkerSymbol::X, "x"),
];

fn parse_marker_symbol(val: &str) -> Option<MarkerSymbol> {
    let v = val.trim();
    MARKER_SYMBOLS.iter().find(|(_, name)| *name == v).map(|(sym, _)| *sym)
}

fn marker_symbol_xml(sym: MarkerSymbol) -> &'static str {
    MARKER_SYMBOLS.iter().find(|(s, _)| *s == sym).map_or("auto", |(_, name)| *name)
}

fn parse_time_unit(val: &str) -> Option<TimeUnit> {
    match val.trim() {
        "days" => Some(TimeUnit::Days),
        "months" => Some(TimeUnit::Months),
        "years" => Some(TimeUnit::Years),
        _ => None,
    }
}

fn time_unit_xml(u: TimeUnit) -> &'static str {
    match u {
        TimeUnit::Days => "days",
        TimeUnit::Months => "months",
        TimeUnit::Years => "years",
    }
}

fn pick_xy_axes<'a>(plot: Option<&'a El>, ids: &[&str]) -> (Option<&'a El>, Option<&'a El>) {
    let Some(plot) = plot else { return (None, None) };
    let by_id = |id: Option<&&str>| {
        let id = *id?;
        plot.children.iter().find(|a| a.name == "valAx" && a.child_val("axId") == Some(id))
    };
    let is_h = |a: &El| a.child_val("axPos").is_some_and(|p| matches!(p, "b" | "t"));
    let is_v = |a: &El| a.child_val("axPos").is_some_and(|p| matches!(p, "l" | "r"));
    // When the group names both value axes, preserve `<c:axId>` order `[x, y]` unless their
    // positions are swapped (`ax0` is vertical and `ax1` is horizontal).
    if let (Some(a0), Some(a1)) = (by_id(ids.first()), by_id(ids.get(1))) {
        return if is_v(a0) && is_h(a1) { (Some(a1), Some(a0)) } else { (Some(a0), Some(a1)) };
    }
    let shown = |a: &El| !a.child("delete").is_some_and(|d| d.flag("val", true));
    let in_pair = |a: &El| ids.is_empty() || a.child_val("axId").is_some_and(|id| ids.contains(&id));
    let pick = |pos: &[&str], exclude_id: Option<&str>| -> Option<&'a El> {
        let fits = |a: &&El| {
            a.name == "valAx"
                && in_pair(a)
                && (exclude_id.is_none() || a.child_val("axId") != exclude_id)
                && a.child_val("axPos").is_some_and(|p| pos.contains(&p))
        };
        let axes = plot.children.iter().filter(fits);
        let ranked: [&dyn Fn(&El) -> bool; 2] = [&shown, &|_| true];
        ranked.into_iter().find_map(|r| axes.clone().find(|a| r(a)))
    };
    let x = pick(&["b", "t"], None).or_else(|| by_id(ids.first()));
    let x_id = x.and_then(|a| a.child_val("axId"));
    let y = pick(&["l", "r"], x_id)
        .or_else(|| by_id(ids.get(1)).filter(|a| x_id.is_none() || a.child_val("axId") != x_id))
        .or_else(|| by_id(ids.first()).filter(|a| x_id.is_none() || a.child_val("axId") != x_id));
    (x, y)
}

fn read_axis(ax: Option<&El>) -> ChartAxis {
    let Some(ax) = ax else { return ChartAxis::default() };
    let scaling = ax.child("scaling");
    let min = scaling.and_then(|s| s.child("min")).and_then(|e| e.attr_f64("val"));
    let max = scaling.and_then(|s| s.child("max")).and_then(|e| e.attr_f64("val"));
    let major_unit = ax.child("majorUnit").and_then(|e| e.attr_f64("val")).filter(|v| *v > 0.0);
    let minor_unit = ax.child("minorUnit").and_then(|e| e.attr_f64("val")).filter(|v| *v > 0.0);
    let num_fmt = ax.child("numFmt").and_then(|nf| {
        let raw = nf.attr("formatCode")?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        match nf.attr_bool("sourceLinked") {
            Some(true) => None,
            Some(false) => Some(raw.to_string()),
            None if trimmed.eq_ignore_ascii_case("General") => None,
            None => Some(raw.to_string()),
        }
    });
    let date_axis = ax.name == "dateAx";
    let base_time_unit = if date_axis { ax.child_val("baseTimeUnit").and_then(parse_time_unit) } else { None };
    let major_time_unit = if date_axis { ax.child_val("majorTimeUnit").and_then(parse_time_unit) } else { None };
    let minor_time_unit = if date_axis { ax.child_val("minorTimeUnit").and_then(parse_time_unit) } else { None };
    ChartAxis { min, max, major_unit, minor_unit, num_fmt, date_axis, base_time_unit, major_time_unit, minor_time_unit }
}

fn read_marker(sel: Option<&El>, grp: Option<&El>, drawn: ChartKind, budget: &mut ChartReadBudget) -> Marker {
    let m = sel.and_then(|e| e.child("marker"));
    let raw_sym = m.and_then(|m| m.child_val("symbol"));
    if raw_sym.is_some_and(|v| v.trim() == "picture") {
        budget.picture_markers_dropped = true;
    }
    let mut symbol = raw_sym.and_then(parse_marker_symbol);
    let size = m.and_then(|m| m.child_val("size")).and_then(|v| v.trim().parse::<u8>().ok()).filter(|&n| (2..=72).contains(&n));
    // For markerless line/stock kinds, `<c:marker><c:symbol val="none"/></c:marker>` is the
    // standard encoding of the kind itself; keep Marker::default() unless a size or other symbol
    // was also specified so plain lines round-trip identically.
    if symbol == Some(MarkerSymbol::None)
        && size.is_none()
        && matches!(drawn, ChartKind::Line | ChartKind::LineStacked | ChartKind::LineStacked100 | ChartKind::Stock)
    {
        symbol = None;
    }
    // Scatter groups with scatterStyle="line" or "smooth" hide markers unless the series overrides.
    if symbol.is_none()
        && drawn == ChartKind::ScatterLines
        && grp.and_then(|g| g.child_val("scatterStyle")).is_some_and(|st| matches!(st, "line" | "smooth"))
    {
        symbol = Some(MarkerSymbol::None);
    }
    Marker { symbol, size }
}

const EMU_PER_PT: f64 = 12_700.0;

/// Parses a legacy OOXML `<c:style val="..."/>` index (`1..=48`), trimming surrounding spaces.
fn parse_chart_style(val: &str) -> Option<u32> {
    val.trim().parse::<u32>().ok().filter(|s| (1..=48).contains(s))
}

fn group_kind(g: &El) -> Option<ChartKind> {
    let grouping = g.child_val("grouping").unwrap_or("standard");
    let stacked = grouping == "stacked";
    let pct = grouping == "percentStacked";
    Some(match g.name.as_str() {
        "barChart" | "bar3DChart" => {
            let bar = g.child_val("barDir") == Some("bar");
            match (bar, stacked, pct) {
                (false, true, _) => ChartKind::ColumnStacked,
                (false, _, true) => ChartKind::ColumnStacked100,
                (false, _, _) => ChartKind::ColumnClustered,
                (true, true, _) => ChartKind::BarStacked,
                (true, _, true) => ChartKind::BarStacked100,
                (true, _, _) => ChartKind::BarClustered,
            }
        }
        "lineChart" | "line3DChart" => {
            if stacked {
                ChartKind::LineStacked
            } else {
                // The group's kind is its first series' (each series may differ; see
                // `series_kind_in`).
                let (plain, marked) =
                    if pct { (ChartKind::LineStacked100, ChartKind::LineStacked100Markers) } else { (ChartKind::Line, ChartKind::LineMarkers) };
                match g.kids("ser").next() {
                    Some(first) => series_kind_in(g, marked, first),
                    None if g.child_val("marker").is_some_and(|v| v == "0" || v == "false") => plain,
                    None => marked,
                }
            }
        }
        "pieChart" | "pie3DChart" => ChartKind::Pie,
        "ofPieChart" => ChartKind::Pie,
        "doughnutChart" => ChartKind::Doughnut,
        "areaChart" | "area3DChart" => {
            if pct {
                ChartKind::AreaStacked100
            } else if stacked {
                ChartKind::AreaStacked
            } else {
                ChartKind::Area
            }
        }
        "scatterChart" => match g.kids("ser").next() {
            _ if g.child_val("scatterStyle") == Some("marker") => ChartKind::Scatter,
            Some(first) => series_kind_in(g, ChartKind::ScatterLines, first),
            None => ChartKind::ScatterLines,
        },
        "bubbleChart" => ChartKind::Bubble,
        "radarChart" => ChartKind::Radar,
        "stockChart" => ChartKind::Stock,
        _ => return None,
    })
}

/// The kind series `s` of group `g` (of kind `k`) is drawn as: in a line or 100% stacked line
/// group its own markers (none when it says so), in a scatter group its own lines; otherwise
/// the group's.
fn series_kind_in(g: &El, k: ChartKind, s: &El) -> ChartKind {
    let marked = || {
        let group_markers = g.child_val("marker").is_none_or(|v| v == "1" || v == "true");
        let none = s.path(&["marker", "symbol"]).and_then(|m| m.attr("val")) == Some("none");
        group_markers && !none
    };
    match k {
        ChartKind::Line | ChartKind::LineMarkers if marked() => ChartKind::LineMarkers,
        ChartKind::Line | ChartKind::LineMarkers => ChartKind::Line,
        ChartKind::LineStacked100 | ChartKind::LineStacked100Markers if marked() => ChartKind::LineStacked100Markers,
        ChartKind::LineStacked100 | ChartKind::LineStacked100Markers => ChartKind::LineStacked100,
        ChartKind::Scatter | ChartKind::ScatterLines if g.child_val("scatterStyle") != Some("marker") => {
            if s.path(&["spPr", "ln"]).is_some_and(|l| l.child("noFill").is_some()) { ChartKind::Scatter } else { ChartKind::ScatterLines }
        }
        k => k,
    }
}

fn rich_title(t: &El) -> Option<String> {
    let tx = t.child("tx")?;
    if let Some(rich) = tx.child("rich") {
        let paras: Vec<String> =
            rich.kids("p").map(|p| p.kids("r").filter_map(|r| r.child("t")).map(|t| t.text.as_str()).collect::<String>()).collect();
        let s = paras.join("\n");
        return if s.is_empty() { None } else { Some(s) };
    }
    if let Some(sr) = tx.child("strRef") {
        if let Some(v) = sr.path(&["strCache", "pt", "v"]) {
            return Some(v.text.clone());
        }
        return sr.child("f").map(|f| f.text.trim().to_string());
    }
    None
}

/// The text of an axis title (`c:title`): its rich text or cached reference, else Excel's default.
fn axis_title(t: &El) -> String {
    rich_title(t).unwrap_or_else(|| "Axis Title".into())
}

// Value axes looked at (and looked up) while finding a chart's primary axes, so a test can check
// the work grows with the file, not with its square.
#[cfg(test)]
thread_local! {
    pub(crate) static VAL_AXIS_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn from_dml_chart(dc: DmlChart, root: Option<&El>, budget: &mut ChartReadBudget) -> (Chart, Vec<PivotSeriesCache>) {
    let plot = root.and_then(|r| r.path(&["chart", "plotArea"]));
    let groups: Vec<&El> = plot.map(|p| p.children.iter().filter(|g| g.name.ends_with("Chart")).collect()).unwrap_or_default();
    fn ax_ids(g: &El) -> Vec<&str> {
        g.kids("axId").filter_map(|a| a.attr("val")).collect()
    }
    // An empty group draws nothing: the chart's kind and axes come from the groups with series
    // (a chart without series from its first group).
    let kinded: Vec<(&El, ChartKind)> = groups.iter().filter_map(|g| group_kind(g).map(|k| (*g, k))).collect();
    let with_series = kinded.iter().any(|(g, _)| g.child("ser").is_some());
    let drawing: Vec<(&El, ChartKind)> = kinded.iter().copied().filter(|(g, _)| !with_series || g.child("ser").is_some()).collect();
    let first_kind = drawing.first().map_or_else(|| map_chart_type(dc.kind, plot), |(_, k)| *k);
    // The primary axes are the pair whose value axis sits left or bottom (a secondary pair is on
    // the right or top), else the first group's; series on other axes are secondary.
    let mut val_sides: HashMap<&str, &str> = HashMap::new();
    for a in plot.into_iter().flat_map(|p| p.kids("valAx")) {
        #[cfg(test)]
        VAL_AXIS_VISITS.with(|n| n.set(n.get().saturating_add(1)));
        if let (Some(id), Some(pos)) = (a.child_val("axId"), a.child_val("axPos")) {
            val_sides.entry(id).or_insert(pos);
        }
    }
    let pairs: Vec<Vec<&str>> = drawing.iter().map(|(g, _)| ax_ids(g)).collect();
    let primary_axes: Vec<&str> = pairs
        .iter()
        .find(|ids| {
            #[cfg(test)]
            VAL_AXIS_VISITS.with(|n| n.set(n.get().saturating_add(1)));
            ids.get(1).is_some_and(|id| matches!(val_sides.get(id).copied(), Some("l" | "b")))
        })
        .or_else(|| pairs.iter().find(|ids| !ids.is_empty()))
        .cloned()
        .unwrap_or_default();
    // The axis titles are the primary pair's (an axis of another pair, or of an empty group, holds
    // another scale's titles), else the first of their kind in the file; a shown axis before a
    // deleted one.
    let primary = |a: &El| a.child_val("axId").is_some_and(|id| primary_axes.contains(&id));
    let shown = |a: &El| !a.child("delete").is_some_and(|c| c.flag("val", true));
    let first_of = |tags: &[&str], pos: &[&str]| -> Option<&El> {
        let fits = |a: &&El| tags.contains(&a.name.as_str()) && (pos.is_empty() || a.child_val("axPos").is_some_and(|p| pos.contains(&p)));
        let axes = plot.into_iter().flat_map(|p| p.children.iter()).filter(fits);
        let ranked: [&dyn Fn(&El) -> bool; 4] = [&|a| primary(a) && shown(a), &shown, &primary, &|_| true];
        ranked.into_iter().find_map(|r| axes.clone().find(|a| r(a)))
    };
    // For axis scaling/formatting, prefer the primary pair's axis over a shown secondary axis so
    // a hidden primary `valAx` is not overwritten by `y2_axis`.
    let primary_of = |tags: &[&str], pos: &[&str]| -> Option<&El> {
        let fits = |a: &&El| tags.contains(&a.name.as_str()) && (pos.is_empty() || a.child_val("axPos").is_some_and(|p| pos.contains(&p)));
        let axes = plot.into_iter().flat_map(|p| p.children.iter()).filter(fits);
        let ranked: [&dyn Fn(&El) -> bool; 4] = [&|a| primary(a) && shown(a), &primary, &shown, &|_| true];
        ranked.into_iter().find_map(|r| axes.clone().find(|a| r(a)))
    };
    // The primary pair's group says whether its axes are both value axes (a scatter's).
    let primary_kind = drawing.iter().zip(&pairs).find(|(_, ids)| **ids == primary_axes).map_or(first_kind, |((_, k), _)| *k);
    let is_xy = matches!(primary_kind, ChartKind::Scatter | ChartKind::ScatterLines | ChartKind::Bubble);
    let (x_ax, y_ax) = if is_xy { pick_xy_axes(plot, &primary_axes) } else { (primary_of(&["catAx", "dateAx"], &[]), primary_of(&["valAx"], &[])) };
    let (x_ax_title, y_ax_title) = if is_xy { (x_ax, y_ax) } else { (first_of(&["catAx", "dateAx"], &[]), first_of(&["valAx"], &[])) };
    let sec_pair = drawing.iter().zip(&pairs).find(|(_, ids)| !ids.is_empty() && **ids != primary_axes);
    let (x2_ax, y2_ax) = if let Some(((_, sec_kind), sec_axes)) = sec_pair {
        if matches!(sec_kind, ChartKind::Scatter | ChartKind::ScatterLines | ChartKind::Bubble) {
            pick_xy_axes(plot, sec_axes)
        } else {
            let in_sec = |a: &&El| a.name == "valAx" && a.child_val("axId").is_some_and(|id| sec_axes.contains(&id));
            let axes = plot.into_iter().flat_map(|p| p.children.iter()).filter(in_sec);
            let horizontal_sec = matches!(sec_kind, ChartKind::BarClustered | ChartKind::BarStacked | ChartKind::BarStacked100);
            let is_val_side =
                |a: &El| a.child_val("axPos").is_some_and(|p| if horizontal_sec { matches!(p, "t" | "b") } else { matches!(p, "r" | "l") });
            let is_second = |a: &El| sec_axes.get(1).is_some_and(|id| a.child_val("axId") == Some(*id));
            let ranked: [&dyn Fn(&El) -> bool; 6] = [
                &|a| shown(a) && is_val_side(a) && is_second(a),
                &|a| shown(a) && is_second(a),
                &|a| shown(a) && is_val_side(a),
                &is_second,
                &shown,
                &|_| true,
            ];
            (None, ranked.into_iter().find_map(|r| axes.clone().find(|a| r(a))))
        }
    } else {
        (None, None)
    };
    let title_of = |a: Option<&El>| a.and_then(|a| a.child("title")).map(axis_title);
    let axis_titles = if plot.is_some() { (title_of(x_ax_title), title_of(y_ax_title)) } else { dc.axis_titles.clone() };
    let x_axis = read_axis(x_ax);
    let show_x2_axis = x2_ax.is_some_and(shown);
    let x2_axis = if show_x2_axis { read_axis(x2_ax) } else { ChartAxis::default() };
    let y_axis = read_axis(y_ax);
    let y2_axis = read_axis(y2_ax);
    // Each series element with its group, axes and the kind its group draws it as (a line's
    // markers and a scatter's lines are the series' own), in the order the shared reader lists them.
    let ser_els: Vec<(&El, &El, bool, ChartKind)> = groups
        .iter()
        .flat_map(|g| {
            let ids = ax_ids(g);
            let sec = !ids.is_empty() && ids != primary_axes;
            let k = group_kind(g);
            g.kids("ser").map(move |s| (*g, s, sec, k.map_or(first_kind, |k| series_kind_in(g, k, s))))
        })
        .collect();
    let series_labels = dc.series.iter().any(|s| s.data_labels == Some(true));
    let pivot = dc.pivot_source.as_deref().map(strip_book).filter(|n| !n.is_empty()).map(str::to_string);
    let series = dc
        .series
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            let (grp, sel, sec, drawn) = match ser_els.get(i).copied() {
                Some((g, el, sec, k)) => (Some(g), Some(el), sec, k),
                None => (None, None, s.secondary_axis, s.kind.map_or(first_kind, |k| map_chart_type(k, plot))),
            };
            let color = s
                .fill
                .as_ref()
                .and_then(|f| match f {
                    DmlFill::Solid { color } => map_dml_color(color),
                    _ => None,
                })
                .or_else(|| {
                    s.line.as_ref().and_then(|l| l.fill.as_ref()).and_then(|f| match f {
                        DmlFill::Solid { color } => map_dml_color(color),
                        _ => None,
                    })
                })
                .or_else(|| sel.and_then(|e| e.path(&["marker", "spPr", "solidFill"])).and_then(dml_color));
            let mut trendline_els = sel
                .into_iter()
                .flat_map(|e| e.kids("trendline").take(16))
                .filter(|e| e.child("trendlineType").and_then(|c| c.attr("val")).and_then(TrendlineType::from_xml).is_some());
            let values_el = sel.and_then(|e| e.child("val").or_else(|| e.child("yVal")));
            let series = Series {
                name: s.refs.name.as_deref().map(chart_ref_from_file).or_else(|| (!s.name.is_empty()).then(|| literal_name_from_file(s.name))),
                categories: s
                    .refs
                    .categories
                    .as_deref()
                    .map(chart_ref_from_file)
                    .or_else(|| literal_array(sel.and_then(|e| e.child("cat").or_else(|| e.child("xVal"))), budget)),
                values: s.refs.values.as_deref().map(chart_ref_from_file).or_else(|| literal_array(values_el, budget)).unwrap_or_default(),
                bubble_sizes: s
                    .refs
                    .sizes
                    .as_deref()
                    .map(chart_ref_from_file)
                    .or_else(|| literal_array(sel.and_then(|e| e.child("bubbleSize")), budget)),
                color,
                secondary: sec,
                kind: None,
                quartiles: Default::default(),
                smooth: sel.map_or(s.smooth, |e| e.child("smooth").is_some_and(|c| c.flag("val", true))),
                marker: read_marker(sel, grp, drawn, budget),
                trendlines: s.trendlines.iter().map(|t| map_trendline(t, trendline_els.next())).collect(),
                number_format: values_el
                    .filter(|v| v.child("numRef").is_none())
                    .and_then(|v| v.path(&["numLit", "formatCode"]))
                    .map(|c| c.text.trim())
                    .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("General"))
                    .map(str::to_string),
                innermost_categories: false,
            };
            // A PivotChart's series keep their cached points, sorted with them below.
            let cache = pivot.is_some().then(|| sel.map(|e| pivot_series_cache(e, budget)).unwrap_or_default());
            (series, drawn, sel, cache)
        })
        .collect::<Vec<_>>();
    // Series in the order the file gives them (`c:order`), whichever group holds them.
    let order = |e: Option<&El>| e.and_then(|s| s.child_val("order")).and_then(|v| v.parse::<u32>().ok());
    let mut series = series;
    if series.iter().all(|(_, _, e, _)| order(*e).is_some()) {
        series.sort_by_key(|(_, _, e, _)| order(*e));
    }
    let mut drawn = Vec::with_capacity(series.len());
    let mut caches = Vec::new();
    let series: Vec<Series> = series
        .into_iter()
        .map(|(s, k, _, cache)| {
            drawn.push(k);
            caches.extend(cache);
            s
        })
        .collect();
    let legend = match dc.legend.as_deref() {
        None => LegendPos::None,
        Some("b") => LegendPos::Bottom,
        Some("t") => LegendPos::Top,
        Some("l") => LegendPos::Left,
        Some(_) => LegendPos::Right,
    };
    let hole_size =
        if plot.is_some_and(|p| p.child("doughnutChart").is_some()) { (dc.hole_size * 100.0).round().clamp(10.0, 90.0) as u8 } else { 75 };
    // No `<c:title>`: an automatic title (a lone series' name), unless the file deleted it.
    let title = match root.and_then(|r| r.child("chart")) {
        Some(c) => match c.child("title") {
            Some(t) => rich_title(t).or(dc.title),
            None if c.child("autoTitleDeleted").is_some_and(|d| d.flag("val", true)) => Some(String::new()),
            None => None,
        },
        None => dc.title,
    };
    let mut ch = Chart {
        id: 0,
        kind: first_kind,
        anchor: Default::default(),
        title,
        series,
        legend,
        data_labels: dc.data_labels || series_labels,
        data_table: dc.data_table.map(|t| ChartDataTable {
            show_keys: t.show_keys,
            horizontal_border: t.horizontal_border,
            vertical_border: t.vertical_border,
            outline: t.outline,
        }),
        gridlines: dc.gridlines,
        // Excel can wrap the legacy chart style in mc:AlternateContent.
        // The c14 Choice uses different IDs, so read the c:style Fallback.
        style: root
            .and_then(|r| {
                r.child_val("style").and_then(parse_chart_style).or_else(|| {
                    r.kids("AlternateContent")
                        .filter_map(|wrapper| wrapper.child("Fallback"))
                        .find_map(|fallback| fallback.child_val("style").and_then(parse_chart_style))
                })
            })
            .or_else(|| (1..=48).contains(&dc.style).then_some(dc.style))
            .unwrap_or(Chart::DEFAULT_STYLE),
        hole_size,
        first_slice_angle: dc.first_slice_angle,
        x_title: axis_titles.0,
        y_title: axis_titles.1,
        x_axis,
        x2_axis,
        show_x2_axis,
        y_axis,
        y2_axis,
        source: None,
        by_rows: false,
        pivot,
    };
    // Series of one family are one chart; series of other families make a combination chart.
    ch.set_drawn_kinds(&drawn, first_kind);
    (ch, caches)
}

/// A chart part, with the cached points of each series when it is a PivotChart (empty otherwise),
#[cfg(test)]
pub(crate) fn read_chart(root: &El) -> Option<(Chart, Vec<PivotSeriesCache>)> {
    let mut budget = ChartReadBudget::new();
    read_chart_with_budget(root, &mut budget)
}

pub(crate) fn read_chart_with_budget(root: &El, budget: &mut ChartReadBudget) -> Option<(Chart, Vec<PivotSeriesCache>)> {
    let craft = to_craft_el(root);
    let dc = craft_drawingml::chart::read::chart_from(&craft)?;
    Some(from_dml_chart(dc, Some(root), budget))
}

// ---------------------------------------------------------------- writing

#[derive(Clone, Copy, PartialEq)]
enum G {
    Bar { bar: bool, grouping: &'static str },
    Line { grouping: &'static str, markers: bool },
    Pie,
    Doughnut,
    Area { grouping: &'static str },
    Scatter { lines: bool },
    Bubble,
    Radar,
    Stock,
}

/// The kind of axes a group is drawn on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Axes {
    /// None: pie and doughnut.
    None,
    /// Categories across, values up: columns, lines, areas, stock, radar.
    Category,
    /// Categories down, values across: horizontal bars.
    Horizontal,
    /// Values both ways: scatter and bubble.
    Values,
}

fn axes_of(g: G) -> Axes {
    match g {
        G::Pie | G::Doughnut => Axes::None,
        G::Bar { bar: true, .. } => Axes::Horizontal,
        G::Scatter { .. } | G::Bubble => Axes::Values,
        _ => Axes::Category,
    }
}

/// Group `g` drawn on axes of kind `family`: itself where it fits, else the nearest group that
/// does (a line-like series as lines, others as columns, bars or scatter).
fn fit_axes(g: G, family: Axes) -> G {
    let own = axes_of(g);
    if own == family || family == Axes::None {
        return g;
    }
    let line_like = matches!(g, G::Line { .. } | G::Area { .. } | G::Radar | G::Scatter { .. });
    match family {
        Axes::None => g,
        Axes::Category if line_like => G::Line { grouping: "standard", markers: false },
        Axes::Category => G::Bar { bar: false, grouping: "clustered" },
        Axes::Horizontal => G::Bar { bar: true, grouping: "clustered" },
        Axes::Values => G::Scatter { lines: true },
    }
}

fn group_for(k: ChartKind) -> G {
    match k {
        ChartKind::ColumnStacked => G::Bar { bar: false, grouping: "stacked" },
        ChartKind::ColumnStacked100 => G::Bar { bar: false, grouping: "percentStacked" },
        ChartKind::BarClustered => G::Bar { bar: true, grouping: "clustered" },
        ChartKind::BarStacked => G::Bar { bar: true, grouping: "stacked" },
        ChartKind::BarStacked100 => G::Bar { bar: true, grouping: "percentStacked" },
        ChartKind::Line => G::Line { grouping: "standard", markers: false },
        ChartKind::LineMarkers => G::Line { grouping: "standard", markers: true },
        ChartKind::LineStacked => G::Line { grouping: "stacked", markers: false },
        ChartKind::LineStacked100 => G::Line { grouping: "percentStacked", markers: false },
        ChartKind::LineStacked100Markers => G::Line { grouping: "percentStacked", markers: true },
        ChartKind::Pie => G::Pie,
        ChartKind::Doughnut => G::Doughnut,
        ChartKind::Area => G::Area { grouping: "standard" },
        ChartKind::AreaStacked => G::Area { grouping: "stacked" },
        ChartKind::AreaStacked100 => G::Area { grouping: "percentStacked" },
        ChartKind::Scatter => G::Scatter { lines: false },
        ChartKind::ScatterLines => G::Scatter { lines: true },
        ChartKind::Bubble => G::Bubble,
        ChartKind::Radar => G::Radar,
        ChartKind::Stock => G::Stock,
        // Combo charts start from clustered columns; chartex kinds have their own part.
        _ => G::Bar { bar: false, grouping: "clustered" },
    }
}

const MAX_CACHE: u64 = 100_000;

/// The sheet and range a single-area reference or reference-valued name points to.
fn ref_target(wb: &Workbook, sheet_idx: usize, f: &str) -> Option<(usize, RangeRef)> {
    let areas = wb.reference_areas(sheet_idx, f)?;
    let [area] = areas.as_slice() else { return None };
    Some(*area)
}

/// Values of a same-workbook reference or reference-valued name, in union/row-major order.
pub(crate) fn ref_values(wb: &Workbook, sheet_idx: usize, f: &str) -> Option<Vec<Value>> {
    let areas = wb.reference_areas(sheet_idx, f)?;
    let mut values = Vec::new();
    for (si, mut range) in areas {
        let sheet = wb.sheet(si)?;
        // Whole columns/rows keep their start so point indices keep matching the reference.
        if let Some(u) = sheet.used_range() {
            if range.is_full_cols() {
                range.end.row = range.end.row.min(u.end.row.max(range.start.row));
            }
            if range.is_full_rows() {
                range.end.col = range.end.col.min(u.end.col.max(range.start.col));
            }
        }
        if range.count() > MAX_CACHE.saturating_sub(values.len() as u64) {
            return None;
        }
        values.extend(range.iter().map(|c| sheet.value(c)));
    }
    Some(values)
}

fn is_ref(f: &str) -> bool {
    matches!(gridcraft_formula::parse(f), Ok(Expr::Ref(_)))
}

/// The items of an array constant (`{1,"a";#N/A,2}`), row-major; nothing for anything else.
fn array_items(f: &str) -> Vec<Expr> {
    match gridcraft_formula::parse(f) {
        Ok(Expr::Array(rows)) => rows.into_iter().flatten().collect(),
        _ => Vec::new(),
    }
}
/// A chart reference for `<c:f>`. Excel needs a name qualified there: with a bare `Name` it
/// draws the whole chart blank, with no repair prompt (observed in Excel for Windows,
/// Microsoft 365). A workbook-scoped name is written `[0]!Name`, as Excel writes it, a
/// sheet-scoped one `Sheet!Name`; an undefined name gets `[0]!`, as the file it came from had.
fn chart_ref_to_file(wb: &Workbook, si: usize, f: &str) -> String {
    let on_sheet = |i: usize, n: &str| wb.sheet(i).map(|sh| format!("{}!{n}", gridcraft_formula::quote_sheet(&sh.name)));
    match wb.name_reference(si, f) {
        Some((Some(i), n, _)) => on_sheet(i, &n).unwrap_or_else(|| crate::fmla::text_to_file(f)),
        Some((None, n, def)) => {
            def.and_then(|d| d.scope).and_then(|i| on_sheet(i, &n)).unwrap_or_else(|| format!("{}{n}", gridcraft_formula::WORKBOOK_NAME_PREFIX))
        }
        None => crate::fmla::text_to_file(f),
    }
}

/// A series name that refers to a defined name (as opposed to literal text that parses as one).
fn is_defined_name(wb: &Workbook, si: usize, f: &str) -> bool {
    wb.name_reference(si, f).is_some_and(|(_, _, d)| d.is_some())
}

/// `fmt` is the format code saved with literal values (`numLit`); references save their cells'.
fn num_data(tag: &str, f: Option<&str>, fmt: Option<&str>, wb: &Workbook, si: usize) -> String {
    let f = f.unwrap_or("").trim();
    if f.is_empty() {
        return format!("<c:{tag}><c:numLit><c:ptCount val=\"0\"/></c:numLit></c:{tag}>");
    }
    if f.starts_with('{') {
        let items = array_items(f);
        let fmt = esc(fmt.unwrap_or("General"));
        let mut s = format!("<c:{tag}><c:numLit><c:formatCode>{fmt}</c:formatCode><c:ptCount val=\"{}\"/>", items.len());
        for (i, e) in items.iter().enumerate() {
            let n = match e {
                Expr::Number(n) => Some(*n),
                Expr::Unary(gridcraft_formula::UnOp::Neg, x) => match **x {
                    Expr::Number(n) => Some(-n),
                    _ => None,
                },
                _ => None,
            };
            // Anything else (`#N/A`, text) is a gap: its index is left out.
            if let Some(n) = n {
                let _ = write!(s, "<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", num(n));
            }
        }
        let _ = write!(s, "</c:numLit></c:{tag}>");
        return s;
    }
    let mut s = format!("<c:{tag}><c:numRef><c:f>{}</c:f>", esc(&chart_ref_to_file(wb, si, f)));
    if let Some(vals) = ref_values(wb, si, f) {
        let _ = write!(s, "<c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"{}\"/>", vals.len());
        for (i, v) in vals.iter().enumerate() {
            if let Value::Number(n) = v {
                let _ = write!(s, "<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", num(*n));
            }
        }
        s.push_str("</c:numCache>");
    }
    let _ = write!(s, "</c:numRef></c:{tag}>");
    s
}

/// Splits the inside of an array constant on `,` and `;` outside double quotes; inside quotes `""` is a literal quote.
/// Unquoted items are trimmed; quoted ones keep the text between the quotes and drop the spaces around them.
fn split_array_items(inner: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut in_quote = false;
    let mut chars = inner.chars().peekable();
    let finish = |cur: &mut String, quoted: &mut bool| {
        let text = std::mem::take(cur);
        let item = if *quoted { text } else { text.trim().to_string() };
        *quoted = false;
        item
    };
    while let Some(c) = chars.next() {
        match c {
            '"' if in_quote && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => {
                if !quoted && cur.trim().is_empty() {
                    cur.clear();
                }
                in_quote = !in_quote;
                quoted = true;
            }
            ',' | ';' if !in_quote => items.push(finish(&mut cur, &mut quoted)),
            c if quoted && !in_quote && c.is_whitespace() => {}
            _ => cur.push(c),
        }
    }
    items.push(finish(&mut cur, &mut quoted));
    items
}

fn str_data(tag: &str, f: &str, wb: &Workbook, si: usize) -> String {
    let f = f.trim();
    if f.starts_with('{') {
        let vals = split_array_items(f.trim_matches(|c| c == '{' || c == '}'));
        let mut s = format!("<c:{tag}><c:strLit><c:ptCount val=\"{}\"/>", vals.len());
        for (i, v) in vals.iter().enumerate() {
            let _ = write!(s, "<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(v));
        }
        let _ = write!(s, "</c:strLit></c:{tag}>");
        return s;
    }
    let mut s = format!("<c:{tag}><c:strRef><c:f>{}</c:f>", esc(&chart_ref_to_file(wb, si, f)));
    if let Some(vals) = ref_values(wb, si, f) {
        let _ = write!(s, "<c:strCache><c:ptCount val=\"{}\"/>", vals.len());
        for (i, v) in vals.iter().enumerate() {
            if !v.is_empty() {
                let _ = write!(s, "<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(&v.display()));
            }
        }
        s.push_str("</c:strCache>");
    }
    let _ = write!(s, "</c:strRef></c:{tag}>");
    s
}

/// Keep a file's literal label distinct from a parenthesized or synthetic chart name.
/// Formula-bearing `c:f`/`cx:f` text never passes through this literal boundary.
pub(crate) fn literal_name_from_file(text: String) -> String {
    let trimmed = text.trim();
    let bare = trimmed.strip_prefix(gridcraft_formula::WORKBOOK_NAME_PREFIX).unwrap_or(trimmed);
    let synthetic = bare.get(0.."_xlchart.".len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case("_xlchart."));
    if synthetic || matches!(gridcraft_formula::parse(trimmed), Ok(Expr::Paren(_))) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text }
}

/// The text of a literal series name: a quoted formula literal (`"Sales ""East"""`) without its
/// quotes and with `""` read as `"`; bare text as is.
pub(crate) fn literal_text(n: &str) -> std::borrow::Cow<'_, str> {
    match n.trim().strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        Some(t) => t.replace("\"\"", "\"").into(),
        None => n.into(),
    }
}

/// `<c:cat>` of a series: a string reference, or a multi-level one (`multiLvlStrRef`) when the
/// category range has more columns than a column of values (or more rows than a row of values:
/// year beside month). Its cache lists the innermost level first, then each outer level with
/// only the cells that start a group, as Excel writes it.
fn cat_data(f: &str, values: &str, wb: &Workbook, si: usize) -> String {
    multi_level_cat(f.trim(), values, wb, si).unwrap_or_else(|| str_data("cat", f, wb, si))
}

fn multi_level_cat(f: &str, values: &str, wb: &Workbook, si: usize) -> Option<String> {
    let (sheet, range) = ref_target(wb, si, f)?;
    let value_range = ref_target(wb, si, values).map(|(_, r)| r);
    let levels = category_levels(&range, value_range.as_ref())?;
    if range.count() > MAX_CACHE {
        return None;
    }
    let sheet = wb.sheet(sheet)?;
    let (w, h) = (range.width() as usize, range.height() as usize);
    let text = |row: usize, col: usize| -> String {
        let v = range.start.offset(row as i64, col as i64).map(|c| sheet.value(c));
        v.filter(|v| !v.is_empty()).map(|v| v.display()).unwrap_or_default()
    };
    // The innermost level (nearest the values), then the outer ones.
    let (n, lvls): (usize, Vec<Vec<String>>) = if levels.by_columns {
        (h, (0..=levels.outer as usize).filter_map(|k| (w - 1).checked_sub(k)).map(|c| (0..h).map(|r| text(r, c)).collect()).collect())
    } else {
        (w, (0..=levels.outer as usize).filter_map(|k| (h - 1).checked_sub(k)).map(|r| (0..w).map(|c| text(r, c)).collect()).collect())
    };
    let mut s = format!("<c:cat><c:multiLvlStrRef><c:f>{}</c:f><c:multiLvlStrCache><c:ptCount val=\"{n}\"/>", esc(&chart_ref_to_file(wb, si, f)));
    for lvl in &lvls {
        s.push_str("<c:lvl>");
        for (i, v) in lvl.iter().enumerate() {
            if !v.is_empty() {
                let _ = write!(s, "<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(v));
            }
        }
        s.push_str("</c:lvl>");
    }
    s.push_str("</c:multiLvlStrCache></c:multiLvlStrRef></c:cat>");
    Some(s)
}

/// Series `s` in group `g`, drawn as kind `own`: a line or scatter series keeps its own markers
/// or lines within its group.
fn series_xml(s: &Series, idx: usize, g: G, own: ChartKind, wb: &Workbook, si: usize) -> String {
    let g = match (g, group_for(own)) {
        (G::Line { grouping, .. }, G::Line { markers, .. }) => G::Line { grouping, markers },
        (G::Scatter { .. }, mine @ G::Scatter { .. }) => mine,
        _ => g,
    };
    let mut x = format!("<c:ser><c:idx val=\"{idx}\"/><c:order val=\"{idx}\"/>");
    if let Some(n) = &s.name {
        if is_ref(n) || is_defined_name(wb, si, n) {
            x.push_str(&str_data("tx", n, wb, si));
        } else {
            let _ = write!(x, "<c:tx><c:v>{}</c:v></c:tx>", esc(&literal_text(n)));
        }
    }
    let color = s.color.as_ref().and_then(|c: &Color| srgb(c, &wb.theme));
    let line_like = matches!(g, G::Line { .. } | G::Radar | G::Scatter { lines: true });
    let scatter_no_line = g == (G::Scatter { lines: false });
    match (&color, line_like) {
        (Some(c), true) => {
            let _ = write!(x, "<c:spPr><a:ln w=\"28575\" cap=\"rnd\"><a:solidFill>{c}</a:solidFill><a:round/></a:ln></c:spPr>");
        }
        (_, false) if scatter_no_line => {
            x.push_str("<c:spPr><a:ln w=\"19050\"><a:noFill/></a:ln></c:spPr>");
        }
        (Some(c), false) => {
            let _ = write!(x, "<c:spPr><a:solidFill>{c}</a:solidFill></c:spPr>");
        }
        (None, _) if g == G::Stock => x.push_str("<c:spPr><a:ln w=\"19050\"><a:noFill/></a:ln></c:spPr>"),
        _ => {}
    }
    match g {
        G::Bar { .. } | G::Bubble => x.push_str("<c:invertIfNegative val=\"0\"/>"),
        G::Line { .. } | G::Scatter { .. } | G::Radar | G::Stock => {
            let marker_fill = scatter_no_line.then_some(color.as_deref()).flatten();
            let default_scatter_marker = marker_fill.is_some() && s.marker.symbol.is_none();
            let sym = s.marker.symbol.or(if matches!(g, G::Line { markers: false, .. } | G::Stock) {
                Some(MarkerSymbol::None)
            } else if default_scatter_marker {
                Some(MarkerSymbol::Circle)
            } else {
                None
            });
            let sz = s.marker.size.filter(|&n| (2..=72).contains(&n)).or(default_scatter_marker.then_some(5));
            if sym.is_some() || sz.is_some() || marker_fill.is_some() {
                x.push_str("<c:marker>");
                if let Some(sym) = sym {
                    let _ = write!(x, "<c:symbol val=\"{}\"/>", marker_symbol_xml(sym));
                }
                if let Some(sz) = sz {
                    let _ = write!(x, "<c:size val=\"{sz}\"/>");
                }
                if let Some(c) = marker_fill {
                    let _ = write!(x, "<c:spPr><a:solidFill>{c}</a:solidFill></c:spPr>");
                }
                x.push_str("</c:marker>");
            }
        }
        _ => {}
    }
    // Trendlines sit between dLbls and the data in CT_LineSer, CT_BarSer, CT_AreaSer,
    // CT_ScatterSer and CT_BubbleSer; pie and radar series have none.
    if !matches!(g, G::Pie | G::Doughnut | G::Radar) {
        for t in &s.trendlines {
            x.push_str(&trendline_xml(t, wb));
        }
    }
    match g {
        G::Scatter { .. } | G::Bubble => {
            if let Some(c) = &s.categories {
                x.push_str(&num_data("xVal", Some(c), None, wb, si));
            }
            x.push_str(&num_data("yVal", Some(&s.values), s.number_format.as_deref(), wb, si));
            if g == G::Bubble {
                x.push_str(&num_data("bubbleSize", s.bubble_sizes.as_deref().or(Some(&s.values)), None, wb, si));
                x.push_str("<c:bubble3D val=\"0\"/>");
            } else {
                let _ = write!(x, "<c:smooth val=\"{}\"/>", s.smooth as u8);
            }
        }
        _ => {
            if let Some(c) = &s.categories {
                x.push_str(&cat_data(c, &s.values, wb, si));
            }
            x.push_str(&num_data("val", Some(&s.values), s.number_format.as_deref(), wb, si));
            if matches!(g, G::Line { .. }) {
                let _ = write!(x, "<c:smooth val=\"{}\"/>", s.smooth as u8);
            }
        }
    }
    x.push_str("</c:ser>");
    x
}

/// `<c:trendline>` with children in schema order: name, spPr, trendlineType, order, period,
/// forward, backward, intercept, dispRSqr, dispEq, trendlineLbl.
fn trendline_xml(t: &Trendline, wb: &Workbook) -> String {
    let mut x = String::from("<c:trendline>");
    if let Some(n) = &t.name {
        let _ = write!(x, "<c:name>{}</c:name>", esc(n));
    }
    let color = t.color.as_ref().and_then(|c| srgb(c, &wb.theme));
    if color.is_some() || t.width.is_some() || t.dash.is_some() {
        x.push_str("<c:spPr><a:ln");
        if let Some(w) = t.width.filter(|w| w.is_finite()) {
            // ST_LineWidth: 0..=20116800 EMU.
            let _ = write!(x, " w=\"{}\"", (f64::from(w) * EMU_PER_PT).round().clamp(0.0, 20_116_800.0) as i64);
        }
        x.push_str(" cap=\"rnd\">");
        if let Some(c) = &color {
            let _ = write!(x, "<a:solidFill>{c}</a:solidFill>");
        }
        if let Some(d) = t.dash.and_then(|d| DASHES.iter().find(|(k, _)| *k == d)) {
            let _ = write!(x, "<a:prstDash val=\"{}\"/>", d.1);
        }
        x.push_str("</a:ln></c:spPr>");
    }
    let ty = match t.kind {
        TrendlineKind::Linear => "linear",
        TrendlineKind::Exponential => "exp",
        TrendlineKind::Logarithmic => "log",
        TrendlineKind::Polynomial(_) => "poly",
        TrendlineKind::Power => "power",
        TrendlineKind::MovingAverage(_) => "movingAvg",
    };
    let _ = write!(x, "<c:trendlineType val=\"{ty}\"/>");
    match t.kind {
        TrendlineKind::Polynomial(o) => {
            let _ = write!(x, "<c:order val=\"{}\"/>", o.clamp(2, 6));
        }
        TrendlineKind::MovingAverage(p) => {
            let _ = write!(x, "<c:period val=\"{}\"/>", p.clamp(2, 255));
        }
        _ => {}
    }
    for (tag, v) in [("forward", t.forward), ("backward", t.backward)] {
        if v.is_finite() && v > 0.0 {
            let _ = write!(x, "<c:{tag} val=\"{}\"/>", num(v));
        }
    }
    if let Some(i) = t.intercept.filter(|i| i.is_finite()) {
        let _ = write!(x, "<c:intercept val=\"{}\"/>", num(i));
    }
    let _ = write!(x, "<c:dispRSqr val=\"{}\"/><c:dispEq val=\"{}\"/>", t.display_r_squared as u8, t.display_equation as u8);
    if t.display_r_squared || t.display_equation {
        x.push_str("<c:trendlineLbl><c:numFmt formatCode=\"General\" sourceLinked=\"0\"/></c:trendlineLbl>");
    }
    x.push_str("</c:trendline>");
    x
}

fn dlbls(show: bool) -> String {
    format!(
        "<c:dLbls><c:showLegendKey val=\"0\"/><c:showVal val=\"{}\"/><c:showCatName val=\"0\"/><c:showSerName val=\"0\"/><c:showPercent val=\"0\"/><c:showBubbleSize val=\"0\"/></c:dLbls>",
        show as u8
    )
}

/// Group `g` of `series`, each drawn as its kind in `kinds` (by series index).
fn group_xml(g: G, series: &[(usize, &Series)], kinds: &[ChartKind], ch: &Chart, axes: (u32, u32), wb: &Workbook, si: usize) -> String {
    let sers: String =
        series.iter().map(|(i, s)| series_xml(s, *i, g, kinds.get(*i).copied().unwrap_or(ChartKind::ColumnClustered), wb, si)).collect();
    let dl = dlbls(ch.data_labels);
    let ax = format!("<c:axId val=\"{}\"/><c:axId val=\"{}\"/>", axes.0, axes.1);
    match g {
        G::Bar { bar, grouping } => {
            let overlap = if grouping == "clustered" { String::new() } else { "<c:overlap val=\"100\"/>".into() };
            format!(
                "<c:barChart><c:barDir val=\"{}\"/><c:grouping val=\"{grouping}\"/><c:varyColors val=\"0\"/>{sers}{dl}<c:gapWidth val=\"150\"/>{overlap}{ax}</c:barChart>",
                if bar { "bar" } else { "col" }
            )
        }
        // Each series states its own markers; an empty group's say whether the chart has them.
        G::Line { grouping, markers } => format!(
            "<c:lineChart><c:grouping val=\"{grouping}\"/><c:varyColors val=\"0\"/>{sers}{dl}<c:marker val=\"{}\"/>{ax}</c:lineChart>",
            u8::from(markers || !series.is_empty())
        ),
        G::Pie => format!("<c:pieChart><c:varyColors val=\"1\"/>{sers}{dl}<c:firstSliceAng val=\"{}\"/></c:pieChart>", ch.first_slice_angle % 360),
        G::Doughnut => format!(
            "<c:doughnutChart><c:varyColors val=\"1\"/>{sers}{dl}<c:firstSliceAng val=\"{}\"/><c:holeSize val=\"{}\"/></c:doughnutChart>",
            ch.first_slice_angle % 360,
            ch.hole_size.clamp(10, 90)
        ),
        G::Area { grouping } => format!("<c:areaChart><c:grouping val=\"{grouping}\"/><c:varyColors val=\"0\"/>{sers}{dl}{ax}</c:areaChart>"),
        // Each series states its own lines; an empty group's style says whether the chart has them.
        G::Scatter { lines } => {
            let style = if lines || !series.is_empty() { "lineMarker" } else { "marker" };
            format!("<c:scatterChart><c:scatterStyle val=\"{style}\"/><c:varyColors val=\"0\"/>{sers}{dl}{ax}</c:scatterChart>")
        }
        G::Bubble => {
            format!("<c:bubbleChart><c:varyColors val=\"0\"/>{sers}{dl}<c:bubbleScale val=\"100\"/><c:showNegBubbles val=\"0\"/>{ax}</c:bubbleChart>")
        }
        G::Radar => format!("<c:radarChart><c:radarStyle val=\"marker\"/><c:varyColors val=\"0\"/>{sers}{dl}{ax}</c:radarChart>"),
        G::Stock => format!("<c:stockChart>{sers}{dl}<c:hiLowLines/>{ax}</c:stockChart>"),
    }
}

fn title_xml(t: &str) -> String {
    let mut s = String::from("<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/>");
    for line in t.split('\n') {
        let _ = write!(s, "<a:p><a:pPr><a:defRPr/></a:pPr><a:r><a:t>{}</a:t></a:r></a:p>", esc(line));
    }
    s.push_str("</c:rich></c:tx><c:overlay val=\"0\"/></c:title>");
    s
}

struct Ax<'a> {
    cat: bool,
    id: u32,
    cross: u32,
    pos: &'a str,
    delete: bool,
    grid: bool,
    title: Option<&'a str>,
    crosses_max: bool,
    axis: &'a ChartAxis,
}

fn axis_xml(a: &Ax<'_>) -> String {
    // Omit inverted or degenerate bounds (`min >= max`), which Excel rejects.
    let min = a.axis.min.filter(|v| v.is_finite());
    let max = a.axis.max.filter(|v| v.is_finite());
    let (min, max) = match (min, max) {
        (Some(lo), Some(hi)) if lo >= hi => (None, None),
        pair => pair,
    };
    let major_unit = a.axis.major_unit.filter(|v| v.is_finite() && *v > 0.0);
    let minor_unit = a.axis.minor_unit.filter(|v| v.is_finite() && *v > 0.0);
    let tag = if !a.cat {
        "valAx"
    } else if a.axis.date_axis {
        "dateAx"
    } else {
        "catAx"
    };
    let mut s = format!("<c:{tag}><c:axId val=\"{}\"/><c:scaling><c:orientation val=\"minMax\"/>", a.id);
    if tag != "catAx" {
        // OOXML CT_Scaling child order: logBase, orientation, max, min.
        if let Some(max) = max {
            let _ = write!(s, "<c:max val=\"{}\"/>", num(max));
        }
        if let Some(min) = min {
            let _ = write!(s, "<c:min val=\"{}\"/>", num(min));
        }
    }
    let _ = write!(s, "</c:scaling><c:delete val=\"{}\"/><c:axPos val=\"{}\"/>", a.delete as u8, a.pos);
    if a.grid {
        s.push_str("<c:majorGridlines/>");
    }
    if let Some(t) = a.title {
        s.push_str(&title_xml(t));
    }
    match a.axis.num_fmt.as_deref().filter(|c| !c.trim().is_empty()) {
        Some(code) => {
            let _ = write!(s, "<c:numFmt formatCode=\"{}\" sourceLinked=\"0\"/>", esc_attr(code));
        }
        None => s.push_str("<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/>"),
    }
    let _ = write!(
        s,
        "<c:majorTickMark val=\"out\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/><c:crossAx val=\"{}\"/><c:crosses val=\"{}\"/>",
        a.cross,
        if a.crosses_max { "max" } else { "autoZero" }
    );
    match tag {
        "catAx" => {
            s.push_str("<c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"0\"/></c:catAx>");
        }
        "dateAx" => {
            s.push_str("<c:auto val=\"1\"/><c:lblOffset val=\"100\"/>");
            if let Some(u) = a.axis.base_time_unit {
                let _ = write!(s, "<c:baseTimeUnit val=\"{}\"/>", time_unit_xml(u));
            }
            if let Some(u) = major_unit {
                let _ = write!(s, "<c:majorUnit val=\"{}\"/>", num(u));
            }
            if let Some(u) = a.axis.major_time_unit {
                let _ = write!(s, "<c:majorTimeUnit val=\"{}\"/>", time_unit_xml(u));
            }
            if let Some(u) = minor_unit {
                let _ = write!(s, "<c:minorUnit val=\"{}\"/>", num(u));
            }
            if let Some(u) = a.axis.minor_time_unit {
                let _ = write!(s, "<c:minorTimeUnit val=\"{}\"/>", time_unit_xml(u));
            }
            s.push_str("</c:dateAx>");
        }
        _ => {
            s.push_str("<c:crossBetween val=\"between\"/>");
            if let Some(u) = major_unit {
                let _ = write!(s, "<c:majorUnit val=\"{}\"/>", num(u));
            }
            if let Some(u) = minor_unit {
                let _ = write!(s, "<c:minorUnit val=\"{}\"/>", num(u));
            }
            s.push_str("</c:valAx>");
        }
    }
    s
}

/// A PivotChart link without the workbook in brackets: `[Book.xlsx]Sheet2!PT` → `Sheet2!PT`.
fn strip_book(link: &str) -> &str {
    link.strip_prefix('[').and_then(|r| r.split_once(']')).map_or(link, |(_, rest)| rest)
}

/// Chart part XML for a model chart on sheet `si`.
pub fn write_chart(wb: &Workbook, si: usize, ch: &Chart, book_name: &str) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><c:roundedCorners val=\"0\"/>",
    );
    if (1..=48).contains(&ch.style) {
        let _ = write!(s, "<c:style val=\"{}\"/>", ch.style);
    }
    // A PivotChart names its PivotTable behind the workbook in brackets (`[Book.xlsx]Sheet2!PivotTable1`);
    // without the brackets Excel shows an ordinary chart.
    if let Some(link) = ch.pivot.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        let link = strip_book(link);
        let _ = write!(s, "<c:pivotSource><c:name>[{}]{}</c:name><c:fmtId val=\"0\"/></c:pivotSource>", esc(book_name), esc(link));
    }
    s.push_str("<c:chart>");
    // `None` is the automatic title; an empty title is one that was turned off.
    match &ch.title {
        Some(t) if !t.is_empty() => {
            s.push_str(&title_xml(t));
            s.push_str("<c:autoTitleDeleted val=\"0\"/>");
        }
        Some(_) => s.push_str("<c:autoTitleDeleted val=\"1\"/>"),
        None => s.push_str("<c:autoTitleDeleted val=\"0\"/>"),
    }
    s.push_str("<c:plotArea><c:layout/>");
    let all: Vec<(usize, &Series)> = ch.series.iter().enumerate().collect();
    // A stock chart is one group of its 3 or 4 series (high-low-close, open-high-low-close);
    // other charts get one group per kind their series are drawn as, on each axis, in the order
    // they first appear (a line's markers and a scatter's lines are the series' own).
    let stock = ch.kind == ChartKind::Stock;
    let kinds = ch.series_kinds();
    let group_of = |i: usize| match group_for(kinds.get(i).copied().unwrap_or(ChartKind::ColumnClustered)) {
        G::Line { grouping, .. } => G::Line { grouping, markers: false },
        G::Scatter { .. } => G::Scatter { lines: true },
        g => g,
    };
    // A chart without axes (a pie or doughnut chart) has no secondary axes either: its series
    // are all one group. (A combination chart's pies are drawn as columns, on axes.)
    let has_axes = (0..all.len()).any(|i| axes_of(group_of(i)) != Axes::None);
    let groups = |secondary: bool| {
        let mut out: Vec<(G, Vec<(usize, &Series)>)> = Vec::new();
        for &(i, x) in all.iter().filter(|(_, x)| stock || (x.secondary && has_axes) == secondary) {
            let g = group_of(i);
            match out.iter_mut().find(|(k, _)| *k == g) {
                Some((_, members)) => members.push((i, x)),
                None => out.push((g, vec![(i, x)])),
            }
        }
        // The groups on one pair of axes share its kind of axes; one that can't (a pie beside
        // columns, a scatter beside lines) is drawn in the nearest group that can.
        // A combination chart is drawn on category axes (its series' kinds say how).
        let family = if ch.kind == ChartKind::Combo {
            Axes::Category
        } else {
            out.iter().map(|(g, _)| axes_of(*g)).find(|a| *a != Axes::None).unwrap_or(Axes::None)
        };
        // A stock group holds 3 or 4 series (high-low-close, open-high-low-close); others are
        // lines, which join a line group already there rather than setting its grouping.
        let (out, stock_lines): (Vec<_>, Vec<_>) = out.into_iter().partition(|(g, m)| *g != G::Stock || (3..=4).contains(&m.len()));
        let stock_lines = stock_lines.into_iter().map(|(_, m)| (G::Line { grouping: "standard", markers: false }, m));
        // One group per type on a pair of axes (as Excel keeps them; `Chart::series_kind` gives
        // the series of one type one grouping). Groups that fit the axes come first, so a group
        // moved onto them joins one of its type there rather than setting its grouping.
        let (fits, moved): (Vec<_>, Vec<_>) = out.into_iter().partition(|(g, _)| fit_axes(*g, family) == *g);
        let mut fitted: Vec<(G, Vec<(usize, &Series)>)> = Vec::new();
        let moved = moved.into_iter().chain(stock_lines).map(|(g, m)| (fit_axes(g, family), m));
        for (g, members) in fits.into_iter().chain(moved) {
            match fitted.iter_mut().find(|(k, _)| std::mem::discriminant(k) == std::mem::discriminant(&g)) {
                Some((_, m)) => m.extend(members),
                None => fitted.push((g, members)),
            }
        }
        // Each group's series in their own order.
        for (_, members) in &mut fitted {
            members.sort_by_key(|(i, _)| *i);
        }
        fitted
    };
    let (mut primary, mut sec) = if stock { (groups(false), Vec::new()) } else { (groups(false), groups(true)) };
    // With every series on the secondary axis, that axis is the only one.
    let promoted_secondary = primary.is_empty() && !sec.is_empty();
    if promoted_secondary {
        std::mem::swap(&mut primary, &mut sec);
    }
    // A chart without series still has a group of its kind, or it would not be read back (a
    // stock group must hold series, so an empty stock chart has a line group).
    if primary.is_empty() {
        let g = match group_for(ch.kind) {
            G::Stock => G::Line { grouping: "standard", markers: false },
            g => g,
        };
        primary.push((g, Vec::new()));
    }
    for (g, members) in &primary {
        s.push_str(&group_xml(*g, members, &kinds, ch, (1, 2), wb, si));
    }
    for (g, members) in &sec {
        s.push_str(&group_xml(*g, members, &kinds, ch, (3, 4), wb, si));
    }
    let family = |gs: &[(G, Vec<(usize, &Series)>)]| gs.iter().map(|(g, _)| axes_of(*g)).find(|a| *a != Axes::None).unwrap_or(Axes::None);
    let primary_axes = family(&primary);
    // The primary axes, placed by their kind.
    let (cat, cat_pos, val_pos) = match primary_axes {
        Axes::None => (true, "", ""),
        Axes::Values => (false, "b", "l"),
        Axes::Horizontal => (true, "l", "b"),
        Axes::Category => (true, "b", "l"),
    };
    let x2_vis = ch.show_x2_axis || !ch.x2_axis.is_default();
    if primary_axes != Axes::None {
        s.push_str(&axis_xml(&Ax {
            cat,
            id: 1,
            cross: 2,
            pos: cat_pos,
            delete: false,
            grid: false,
            title: ch.x_title.as_deref(),
            crosses_max: false,
            axis: if promoted_secondary && x2_vis { &ch.x2_axis } else { &ch.x_axis },
        }));
        s.push_str(&axis_xml(&Ax {
            cat: false,
            id: 2,
            cross: 1,
            pos: val_pos,
            delete: false,
            grid: ch.gridlines,
            title: ch.y_title.as_deref(),
            crosses_max: false,
            axis: if promoted_secondary { &ch.y2_axis } else { &ch.y_axis },
        }));
    }
    // The secondary axes: their categories (or x values) hidden unless x2_axis is configured,
    // their values on the far side.
    let sec_axes = family(&sec);
    let (cat, cat_pos, val_pos) = match sec_axes {
        Axes::None => (true, "", ""),
        Axes::Values => (false, if x2_vis { "t" } else { "b" }, "r"),
        Axes::Horizontal => (true, "l", "t"),
        Axes::Category => (true, "b", "r"),
    };
    if !cat_pos.is_empty() {
        let hidden = ChartAxis::default();
        let (x2_cfg, x2_delete) = if sec_axes == Axes::Values && x2_vis { (&ch.x2_axis, false) } else { (&hidden, true) };
        s.push_str(&axis_xml(&Ax {
            cat,
            id: 3,
            cross: 4,
            pos: cat_pos,
            delete: x2_delete,
            grid: false,
            title: None,
            crosses_max: false,
            axis: x2_cfg,
        }));
        s.push_str(&axis_xml(&Ax {
            cat: false,
            id: 4,
            cross: 3,
            pos: val_pos,
            delete: false,
            grid: false,
            title: None,
            crosses_max: true,
            axis: &ch.y2_axis,
        }));
    }
    if let Some(t) = &ch.data_table {
        let _ = write!(
            s,
            "<c:dTable><c:showHorzBorder val=\"{}\"/><c:showVertBorder val=\"{}\"/><c:showOutline val=\"{}\"/><c:showKeys val=\"{}\"/></c:dTable>",
            u8::from(t.horizontal_border),
            u8::from(t.vertical_border),
            u8::from(t.outline),
            u8::from(t.show_keys)
        );
    }
    s.push_str("</c:plotArea>");
    let pos = match ch.legend {
        LegendPos::None => None,
        LegendPos::Bottom => Some("b"),
        LegendPos::Top => Some("t"),
        LegendPos::Left => Some("l"),
        LegendPos::Right => Some("r"),
    };
    if let Some(p) = pos {
        let _ = write!(s, "<c:legend><c:legendPos val=\"{p}\"/><c:overlay val=\"0\"/></c:legend>");
    }
    s.push_str("<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart></c:chartSpace>");
    s
}
