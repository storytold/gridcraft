//! DrawingML charts (`xl/charts/chartN.xml`): reading the common 2-D/3-D chart groups into the
//! model, and writing model charts (with cached series values) from scratch.

use std::collections::HashMap;
use std::fmt::Write as _;

use craft_drawingml::chart::{Chart as DmlChart, ChartType, Trendline as DmlTrendline, TrendlineType};
use craft_drawingml::color::SchemeSlot;
use craft_drawingml::style::{ColorBase, ColorRef as DmlColor, Fill as DmlFill};
use gridcraft_core::{CellRef, RangeRef, Value, category_levels};
use gridcraft_formula::{BinOp, Expr, Reference, SheetSel};
use gridcraft_model::{
    Chart, ChartBlur, ChartDataTable, ChartEffects, ChartGlow, ChartGradient, ChartGradientPath, ChartGradientStop, ChartKind, ChartPattern,
    ChartPictureFill, ChartReflection, ChartShadow, ChartSoftEdge, ChartTile, Color, DefinedName, LegendPos, LineDash, Series, Theme, Trendline,
    TrendlineKind, Workbook,
};
use sha2::Digest as _;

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
}

impl ChartReadBudget {
    pub(crate) fn new() -> Self {
        Self { remaining: MAX_CHART_CACHED_POINTS, exceeded: false }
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

/// The references of a series formula: one area, or a union `(Sheet!$A$1:$A$3,Sheet!$A$5)`.
fn ref_areas<'e>(e: &'e Expr, out: &mut Vec<&'e Reference>) -> bool {
    match e {
        Expr::Ref(r) => {
            out.push(r);
            true
        }
        Expr::Paren(x) => ref_areas(x, out),
        Expr::Binary(BinOp::Union, a, b) => ref_areas(a, out) && ref_areas(b, out),
        _ => false,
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
    let Ok(e) = gridcraft_formula::parse(f) else { return false };
    let mut refs = Vec::new();
    if !ref_areas(&e, &mut refs) {
        return false;
    }
    let mut areas = Vec::with_capacity(refs.len());
    for r in refs {
        let si = match &r.sheet {
            SheetSel::Current => Some(home),
            SheetSel::Named(n) => wb.sheet_index(n),
            SheetSel::Span(..) => None,
        };
        let Some(sheet) = si.and_then(|i| wb.sheet(i)) else { return false };
        areas.push((sheet, r.range()));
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
/// cells are in.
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

/// Excel's file notation for "this workbook" in front of a workbook-scoped defined name.
const THIS_BOOK: &str = "[0]!";

/// A chart reference (`<c:f>`) read from a file → model text: drops a leading `=` and the
/// `[0]!` in front of workbook-scoped names (`[0]!Sales` → `Sales`), which the formula parser
/// would take for a structured reference. External books (`[1]Sheet1!$A$1`), quoted sheet
/// names and string literals are kept as they are.
pub(crate) fn chart_ref_from_file(text: &str) -> String {
    let t = text.trim();
    let t = t.strip_prefix('=').unwrap_or(t);
    let mut out = String::with_capacity(t.len());
    let mut quote: Option<char> = None;
    // The last character kept: `[0]!` only counts at the start or after an operator,
    // never inside a structured reference (`T[[0]]`) or a longer name.
    let mut prev: Option<char> = None;
    let mut i = 0;
    while let Some(c) = t.get(i..).and_then(|r| r.chars().next()) {
        let rest = t.get(i..).unwrap_or("");
        if quote.is_none()
            && rest.starts_with(THIS_BOOK)
            && prev.is_none_or(|p| !(p.is_alphanumeric() || "_.\\[]'\"!$#".contains(p)))
            && rest.get(THIS_BOOK.len()..).and_then(|n| n.chars().next()).is_some_and(|n| n.is_alphabetic() || n == '_' || n == '\\')
        {
            i += THIS_BOOK.len();
            continue;
        }
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (q, Some(open)) if q == open => quote = None,
            _ => {}
        }
        out.push(c);
        prev = Some(c);
        i += c.len_utf8();
    }
    out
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

fn bool_val(e: &El, tag: &str) -> bool {
    e.child(tag).is_some_and(|c| c.flag("val", true))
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

/// Resolves a chart part's `a:blip@r:embed` to the embedded picture (bytes and MIME type).
pub(crate) type PictureLookup<'a> = Option<&'a dyn Fn(&str) -> Option<ChartPictureFill>>;

pub(crate) fn from_dml_chart(
    dc: DmlChart,
    root: Option<&El>,
    budget: &mut ChartReadBudget,
    pictures: PictureLookup<'_>,
    theme: &Theme,
) -> (Chart, Vec<PivotSeriesCache>) {
    let plot = root.and_then(|r| r.path(&["chart", "plotArea"]));
    let custom_format = root.and_then(|root| read_custom_format(root, pictures));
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
    // The primary pair's group says whether its axes are both value axes (a scatter's).
    let primary_kind = drawing.iter().zip(&pairs).find(|(_, ids)| **ids == primary_axes).map_or(first_kind, |((_, k), _)| *k);
    let (x_ax, y_ax) = if matches!(primary_kind, ChartKind::Scatter | ChartKind::ScatterLines | ChartKind::Bubble) {
        (first_of(&["valAx"], &["b", "t"]), first_of(&["valAx"], &["l", "r"]))
    } else {
        (first_of(&["catAx", "dateAx"], &[]), first_of(&["valAx"], &[]))
    };
    let title_of = |a: Option<&El>| a.and_then(|a| a.child("title")).map(axis_title);
    let axis_titles = if plot.is_some() { (title_of(x_ax), title_of(y_ax)) } else { dc.axis_titles.clone() };
    // Each series element with its axes and the kind its group draws it as (a line's markers and
    // a scatter's lines are the series' own), in the order the shared reader lists them.
    let ser_els: Vec<(&El, bool, ChartKind)> = groups
        .iter()
        .flat_map(|g| {
            let ids = ax_ids(g);
            let sec = !ids.is_empty() && ids != primary_axes;
            let k = group_kind(g);
            g.kids("ser").map(move |s| (s, sec, k.map_or(first_kind, |k| series_kind_in(g, k, s))))
        })
        .collect();
    let series_labels = dc.series.iter().any(|s| s.data_labels == Some(true));
    let pivot = dc.pivot_source.as_deref().map(strip_book).filter(|n| !n.is_empty()).map(str::to_string);
    let series = dc
        .series
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            let (sel, sec, drawn) = match ser_els.get(i).copied() {
                Some((el, sec, k)) => (Some(el), sec, k),
                None => (None, s.secondary_axis, s.kind.map_or(first_kind, |k| map_chart_type(k, plot))),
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
            // A series styled only in our extension may save its colour as the writer-generated
            // accent; that accent is not an explicit choice.
            let automatic_accent = sel
                .and_then(|e| e.child_val("idx"))
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|index| custom_format.as_ref().is_some_and(|format| format.series.contains_key(index)))
                .map(|index| Color::Theme(4 + (index % 6) as u8, 0));
            let color = color.filter(|color| Some(color) != automatic_accent.as_ref());
            let mut trendline_els = sel
                .into_iter()
                .flat_map(|e| e.kids("trendline").take(16))
                .filter(|e| e.child("trendlineType").and_then(|c| c.attr("val")).and_then(TrendlineType::from_xml).is_some());
            let values_el = sel.and_then(|e| e.child("val").or_else(|| e.child("yVal")));
            let series = Series {
                name: s.refs.name.as_deref().map(chart_ref_from_file).or_else(|| (!s.name.is_empty()).then_some(s.name)),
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
    let mut series: Vec<Series> = series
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
    let format = match (root, plot) {
        (Some(root), Some(plot)) => read_format(root, plot, &mut series, pictures, &primary_axes, primary_kind, theme),
        _ => Default::default(),
    };
    let mut ch = Chart {
        id: 0,
        kind: first_kind,
        anchor: Default::default(),
        title,
        series,
        legend,
        data_labels: dc.data_labels || series_labels || plot.is_some_and(native_data_labels),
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
            .unwrap_or(2),
        hole_size,
        first_slice_angle: dc.first_slice_angle,
        x_title: axis_titles.0,
        y_title: axis_titles.1,
        source: None,
        by_rows: false,
        pivot,
        format,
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

#[cfg(test)]
pub(crate) fn read_chart_with_budget(root: &El, budget: &mut ChartReadBudget) -> Option<(Chart, Vec<PivotSeriesCache>)> {
    read_chart_media(root, budget, None, &Theme::default())
}

/// Reads a chart part, resolving its picture fills through `pictures` (the chart part's
/// relationship id → media bytes) and native scheme/system colours against `theme`. Without a
/// lookup, native picture fills read as absent.
pub(crate) fn read_chart_media(
    root: &El,
    budget: &mut ChartReadBudget,
    pictures: PictureLookup<'_>,
    theme: &Theme,
) -> Option<(Chart, Vec<PivotSeriesCache>)> {
    let craft = to_craft_el(root);
    let dc = craft_drawingml::chart::read::chart_from(&craft)?;
    Some(from_dml_chart(dc, Some(root), budget, pictures, theme))
}

// ---------------------------------------------------------------- formatting

/// Starts from saved extension overrides, then overlays supported native properties.
/// Absent hidden gridlines retain their stored style; the final result is sanitized before use.
fn read_format(
    root: &El,
    plot: &El,
    series: &mut [Series],
    pictures: PictureLookup<'_>,
    primary: &[&str],
    primary_kind: ChartKind,
    theme: &Theme,
) -> gridcraft_model::ChartFormat {
    let mut format = read_custom_format(root, pictures).unwrap_or_else(|| gridcraft_model::ChartFormat {
        legend_overlay: root.path(&["chart", "legend"]).is_some_and(|l| bool_val(l, "overlay")),
        ..Default::default()
    });
    read_legend_overlay(&mut format, root);
    merge_native_surface_with(&mut format.legend, root.path(&["chart", "legend", "spPr"]), pictures, theme);
    let native_labels = read_data_label_options(&mut format, plot, series, pictures, theme);
    read_axis_format(&mut format, plot, pictures, primary, primary_kind, theme);
    read_series_formats(plot, series, &mut format, pictures, native_labels, theme);
    let bar_chart = plot.children.iter().find(|g| g.name == "barChart");
    format.gap_width = bar_chart.and_then(|group| group.child_val("gapWidth")).and_then(|s| s.parse::<f32>().ok()).filter(|v| *v != 150.0);
    format.overlap = bar_chart.and_then(|group| {
        let overlap = group.child_val("overlap")?.parse::<f32>().ok()?;
        let default_stacked_overlap = overlap == 100.0 && matches!(group.child_val("grouping"), Some("stacked" | "percentStacked"));
        (!default_stacked_overlap).then_some(overlap)
    });
    merge_native_surface_with(&mut format.plot_area, plot.child("spPr"), pictures, theme);
    merge_native_surface_with(&mut format.chart_area, root.child("spPr"), pictures, theme);
    merge_native_text(&mut format, root, plot, pictures, primary, primary_kind, theme);
    sanitize_chart_format(&mut format);
    format
}

/// Reads the primary axes' options and gridline strokes by where each axis is drawn.
fn read_axis_format(
    format: &mut gridcraft_model::ChartFormat,
    plot: &El,
    pictures: PictureLookup<'_>,
    primary: &[&str],
    primary_kind: ChartKind,
    theme: &Theme,
) {
    let scatter = plot
        .children
        .iter()
        .find_map(group_kind)
        .is_some_and(|kind| matches!(kind, ChartKind::Scatter | ChartKind::ScatterLines | ChartKind::Bubble));
    let axis_ids: Vec<(&El, Option<&str>)> =
        plot.children.iter().filter(|a| matches!(a.name.as_str(), "catAx" | "dateAx" | "valAx")).map(|a| (a, a.child_val("axId"))).collect();
    let scatter_axes = matches!(primary_kind, ChartKind::Scatter | ChartKind::ScatterLines | ChartKind::Bubble);
    let horizontal_bars = matches!(primary_kind, ChartKind::BarClustered | ChartKind::BarStacked | ChartKind::BarStacked100);
    let role_is_x = |a: &El| {
        if scatter_axes {
            a.name == "valAx" && matches!(a.child_val("axPos"), Some("b" | "t"))
        } else {
            matches!(a.name.as_str(), "catAx" | "dateAx")
        }
    };
    let primary_axis = |a: &&(&El, Option<&str>)| a.1.is_some_and(|id| primary.contains(&id));
    for role_x in [true, false] {
        let Some((axis, _)) =
            axis_ids.iter().find(|a| role_is_x(a.0) == role_x && primary_axis(a)).or_else(|| axis_ids.iter().find(|a| role_is_x(a.0) == role_x))
        else {
            continue;
        };
        // Axis options (limits, units, number format, line) are read by where the axis is drawn:
        // the renderer's X scale is horizontal even when that is a horizontal bar's value axis.
        // Titles and text roles above keep the category/value mapping.
        // Without `axPos`, the chart kind supplies the usual drawing position.
        let bottom = match axis.child_val("axPos") {
            Some(pos) => matches!(pos, "b" | "t"),
            None if horizontal_bars => !role_x,
            None => role_x,
        };
        read_axis_options(format, axis, bottom, pictures, theme);
    }
    // Gridline stroke orientation follows where the axis is drawn, not its formatting role:
    // a horizontal bar chart's category axis is on the left and its value axis at the bottom.
    for bottom in [true, false] {
        let drawn_bottom = |a: &&(&El, Option<&str>)| matches!(a.0.child_val("axPos"), Some("b" | "t")) == bottom;
        let Some((axis, _)) = axis_ids.iter().find(|a| drawn_bottom(a) && primary_axis(a)).or_else(|| axis_ids.iter().find(|a| drawn_bottom(a)))
        else {
            continue;
        };
        read_gridline_stroke(format, axis, bottom, pictures, theme);
    }
    format.vertical_gridlines = plot
        .children
        .iter()
        .find(|axis| {
            if scatter {
                axis.name == "valAx" && matches!(axis.child_val("axPos"), Some("b" | "t"))
            } else {
                matches!(axis.name.as_str(), "catAx" | "dateAx")
            }
        })
        .is_some_and(|axis| axis.child("majorGridlines").is_some());
}

/// Reads each XML series' native format and overlays the extension's stored per-series fallback.
fn read_series_formats(
    plot: &El,
    series: &mut [Series],
    format: &mut gridcraft_model::ChartFormat,
    pictures: PictureLookup<'_>,
    mut native_labels: std::collections::BTreeMap<usize, (gridcraft_model::ChartDataLabels, bool)>,
    theme: &Theme,
) {
    // Extension keys are native c:idx values. Combo groups can put series in a different XML
    // order, and the model sorts series by c:order, so map each XML series to the position it
    // took in the model before keying overrides by it.
    let xml_series: Vec<&El> = plot.children.iter().filter(|g| group_kind(g).is_some()).flat_map(|g| g.kids("ser")).collect();
    let orders: Option<Vec<u32>> = xml_series
        .iter()
        .map(|s| s.child_val("order").and_then(|v| v.parse::<u32>().ok()))
        .collect::<Option<_>>()
        .filter(|_| xml_series.len() == series.len());
    let mut ranked: Vec<(u32, usize)> = orders.as_ref().map(|orders| orders.iter().copied().zip(0..orders.len()).collect()).unwrap_or_default();
    ranked.sort_by_key(|(key, ordinal)| (*key, *ordinal));
    let ranks: Vec<usize> = ranked.into_iter().enumerate().map(|(rank, (_, ordinal))| (rank, ordinal)).fold(
        vec![0usize; orders.as_ref().map_or(0, Vec::len)],
        |mut table, (rank, ordinal)| {
            if let Some(slot) = table.get_mut(ordinal) {
                *slot = rank;
            }
            table
        },
    );
    let model_index = |ordinal: usize| -> usize {
        match &orders {
            Some(orders) => ranks.get(ordinal).copied().unwrap_or(ordinal.min(orders.len().saturating_sub(1))),
            None => ordinal,
        }
    };
    let custom_series = std::mem::take(&mut format.series);
    let mut series_index = 0;
    for group in plot.children.iter().filter(|g| group_kind(g).is_some()) {
        let Some(kind) = group_kind(group) else { continue };
        let bar_area = matches!(
            kind,
            ChartKind::ColumnClustered
                | ChartKind::ColumnStacked
                | ChartKind::ColumnStacked100
                | ChartKind::BarClustered
                | ChartKind::BarStacked
                | ChartKind::BarStacked100
                | ChartKind::Area
                | ChartKind::AreaStacked
                | ChartKind::AreaStacked100
        );
        for ser in group.kids("ser") {
            let index = model_index(series_index);
            let custom = ser.child_val("idx").and_then(|value| value.parse::<usize>().ok()).and_then(|index| custom_series.get(&index));
            if matches!(kind, ChartKind::Pie | ChartKind::Doughnut | ChartKind::Stock) {
                // These groups keep per-series overrides in the GridCraft extension; native XML
                // intentionally contains only the chart kind's defaults.
                let mut style = custom.cloned().unwrap_or_default();
                style.points = read_series_points(ser, custom, theme);
                if ser.path(&["spPr", "noFill"]).is_some() {
                    // A no-fill series is transparent, not automatic: the writer's transparent
                    // solid keeps it invisible instead of letting Excel apply the accent fill.
                    style.fill_color = Some([0, 0, 0, 0]);
                    style.gradient = None;
                    style.pattern = None;
                    style.picture = None;
                } else if let Some(picture) = read_picture_fill(ser.path(&["spPr", "blipFill"]), pictures) {
                    style.picture = Some(picture);
                    style.gradient = None;
                    style.pattern = None;
                    style.fill_color = None;
                }
                if let Some(effects) = ser.child("spPr").and_then(|sp| sp.child("effectLst")) {
                    style.effects = read_effects(Some(effects));
                }
                if let Some((labels, inherit)) = native_labels.remove(&index) {
                    style.data_labels = Some(labels);
                    style.data_labels_inherit = inherit;
                }
                if style != gridcraft_model::ChartSeriesFormat::default() {
                    format.series.insert(index, style);
                }
                series_index += 1;
                continue;
            }
            let ln = ser.path(&["spPr", "ln"]);
            let marker = ser.child("marker");
            let width = ln.and_then(|l| l.attr("w")).and_then(|w| w.parse::<f32>().ok()).map(|w| w / 12700.0);
            let series_color = series.get(index).and_then(|series| series.color.as_ref());
            // An automatic series writes the palette accent as its native fill. A scheme colour
            // equal to that accent is the writer's default, not an override, so resolving it to
            // RGBA must not turn an automatic series into a styled one.
            let automatic_accent = Color::Theme(4 + (index % 6) as u8, 0);
            let matches_series_color = |native: Option<&Color>| match series_color {
                Some(color) => native == Some(color),
                None => native == Some(&automatic_accent),
            };
            let series_fill = ser.path(&["spPr", "solidFill"]);
            let series_no_fill = ser.path(&["spPr", "noFill"]).is_some();
            let series_picture = if series_no_fill { None } else { read_picture_fill(ser.path(&["spPr", "blipFill"]), pictures) };
            let series_pattern =
                if series_no_fill || series_picture.is_some() { None } else { ser.path(&["spPr", "pattFill"]).and_then(read_pattern) };
            let series_gradient = if series_no_fill || series_picture.is_some() || series_pattern.is_some() {
                None
            } else {
                ser.path(&["spPr", "gradFill"]).and_then(read_gradient)
            };
            let series_fill_color = series_fill.and_then(dml_color);
            let fill_color = if series_no_fill {
                // Transparent: the writer emits a 0-alpha solid so the series stays invisible.
                Some([0, 0, 0, 0])
            } else {
                series_fill.and_then(|fill| read_rgba(fill, theme)).filter(|fill| {
                    series_picture.is_none()
                        && series_pattern.is_none()
                        && (custom.is_some_and(|style| style.fill_color.is_some())
                            || fill[3] != 255
                            || !matches_series_color(series_fill_color.as_ref()))
                })
            };
            let line_fill = ln.and_then(|line| line.child("solidFill"));
            let line_color = line_fill.and_then(|fill| read_rgba(fill, theme)).filter(|fill| {
                bar_area
                    || custom.is_some_and(|style| style.line_color.is_some())
                    || fill[3] != 255
                    || !matches_series_color(line_fill.and_then(dml_color).as_ref())
            });
            let marker_no_fill = marker.and_then(|m| m.path(&["spPr", "noFill"])).is_some();
            let marker_fill_el = marker.and_then(|m| m.path(&["spPr", "solidFill"]));
            let marker_fill_color = marker_fill_el.and_then(dml_color);
            let marker_fill = marker_fill_el.and_then(|fill| read_rgba(fill, theme)).filter(|fill| {
                custom.is_some_and(|style| style.marker_fill.is_some()) || fill[3] != 255 || !matches_series_color(marker_fill_color.as_ref())
            });
            let marker_border_fill = marker.and_then(|m| m.path(&["spPr", "ln", "solidFill"]));
            // White is the writer's generated default border, except when the stored style
            // explicitly configured white: keep that explicit white border.
            let explicit_white = custom.is_some_and(|style| style.marker_border_color == Some([255, 255, 255, 255]));
            let marker_border_color =
                marker_border_fill.and_then(|fill| read_rgba(fill, theme)).filter(|color| *color != [255, 255, 255, 255] || explicit_white);
            // `noFill` hides the marker border even when `w` is positive, as for points and
            // surfaces: reading only `w` would turn a hidden border into a 2pt solid one.
            let marker_border_width =
                marker
                    .and_then(|m| m.path(&["spPr", "ln"]))
                    .and_then(|l| {
                        if l.child("noFill").is_some() { Some(0.0) } else { l.attr("w").and_then(|w| w.parse::<f32>().ok()).map(|w| w / 12700.0) }
                    })
                    .filter(|width| *width != 0.75 || marker_no_fill || marker_border_color.is_some());
            // A scatter group can mix marker-only and line series. The marker-only series keeps
            // the group's circle default; a line series must not inherit it, or its explicit
            // circle would be mistaken for the default and dropped on the next save.
            let marker_kind = if kind == ChartKind::Scatter && series_kind_in(group, kind, ser) == ChartKind::ScatterLines {
                ChartKind::ScatterLines
            } else {
                kind
            };
            let default_marker = match marker_kind {
                ChartKind::Line | ChartKind::LineStacked | ChartKind::LineStacked100 | ChartKind::ScatterLines => Some("none"),
                ChartKind::LineMarkers | ChartKind::LineStacked100Markers | ChartKind::Scatter => Some("circle"),
                _ => None,
            };
            let mut spec = gridcraft_model::ChartSeriesFormat {
                no_line: !matches!(kind, ChartKind::Scatter) && ln.is_some_and(|l| l.child("noFill").is_some()),
                // Only an explicit extension style marks a dash: a native dash alone is not
                // modelled, so a chart written from the model must not emit it.
                dashed: custom.is_some_and(|style| style.dashed),
                marker: marker
                    .and_then(|m| m.child_val("symbol"))
                    .filter(|v| matches!(*v, "none" | "circle" | "square" | "diamond" | "triangle" | "x" | "plus" | "star" | "dash"))
                    .filter(|v| Some(*v) != default_marker)
                    .map(|v| if v == "x" { "cross".into() } else { v.into() }),
                marker_size: marker.and_then(|m| m.child_val("size")).and_then(|v| v.parse().ok()).filter(|size| {
                    // Size 7 is generated only for a styled series. Keep a native-only
                    // size 7, and any size explicitly recorded in our extension.
                    custom.is_some_and(|style| style.marker_size.is_some())
                        || ((*size != 7.0 || custom.is_none()) && (!matches!(kind, ChartKind::Scatter) || *size != 5.0))
                }),
                marker_no_fill,
                marker_fill,
                marker_border_color,
                marker_border_width,
                line_color: line_color.filter(|color| {
                    // Only a writer-generated border is automatic. A native-only dark
                    // border or an explicitly configured dark border must survive.
                    !bar_area || *color != [38, 38, 38, 255] || custom.is_none_or(|style| style.line_color.is_some())
                }),
                fill_color: if series_gradient.is_some() || series_pattern.is_some() { None } else { fill_color },
                gradient: series_gradient,
                pattern: series_pattern,
                picture: series_picture,
                effects: read_effects(ser.child("spPr").and_then(|sp| sp.child("effectLst"))),
                ..Default::default()
            };
            if bar_area {
                // The bar/area writer uses border_width, not line_width. Keep the latter
                // as an extension-only field and normalize the automatic zero-width border.
                spec.line_width = custom.and_then(|style| style.line_width);
                spec.border_width = width.filter(|width| *width != 0.0 || custom.is_some_and(|style| style.border_width == Some(0.0)));
                if ln.is_some_and(|line| line.child("noFill").is_some()) {
                    // A hidden border has no native colour; retain its configured colour
                    // so showing the border later does not discard the user's choice.
                    spec.line_color = custom.and_then(|style| style.line_color);
                }
                if width == Some(0.0) {
                    spec.no_line = custom.is_some_and(|style| style.no_line);
                }
            } else if matches!(kind, ChartKind::Scatter) {
                // A marker-only scatter group encodes its structural no-line default in `spPr`.
                // A series with a real line in that group is still a line series, so keep its
                // width instead of turning every series into marker-only.
                spec.line_width = if series_kind_in(group, kind, ser) == ChartKind::ScatterLines {
                    width.filter(|value| *value != 2.25 && !spec.no_line)
                } else {
                    None
                };
            } else {
                spec.line_width = width.filter(|value| *value != 2.25 && !spec.no_line);
            }
            if custom.is_some_and(|style| style.smooth.is_some())
                && let Some(smooth) = ser.child("smooth")
            {
                spec.smooth = Some(smooth.flag("val", true));
            }
            // The extension is only a fallback: each property DrawingML states natively wins,
            // while a property whose native element is missing keeps its stored value.
            if let Some(custom) = custom {
                merge_stored_series(&mut spec, custom, ser, bar_area);
            }
            if let Some((labels, inherit)) = native_labels.remove(&index) {
                spec.data_labels = Some(labels);
                spec.data_labels_inherit = inherit;
            }
            // The native solid is a fill override when the extension recorded one. Restore the
            // series' own colour from that record so clearing the override can reach it again.
            if series_fill.is_some()
                && let Some(base) = custom.and_then(|style| style.base_fill_color)
                && let Some(s) = series.get_mut(index)
            {
                s.color = (base != Color::Auto).then_some(base);
            }
            spec.points = read_series_points(ser, custom, theme);
            if spec != gridcraft_model::ChartSeriesFormat::default() {
                format.series.insert(index, spec);
            }
            series_index += 1;
        }
    }
}

/// Reads `c:legend/@overlay`. A hidden legend has no native element to state the property, so
/// an extension's stored preference survives until the legend is shown again.
fn read_legend_overlay(format: &mut gridcraft_model::ChartFormat, root: &El) {
    if let Some(legend) = root.path(&["chart", "legend"]) {
        format.legend_overlay = bool_val(legend, "overlay");
    }
}

/// The model name of a DrawingML data-label position (`ctr` → `center`, `t` → `above`).
pub(crate) fn label_position_to_model(value: &str) -> Option<&'static str> {
    Some(match value {
        "center" | "ctr" => "center",
        "insideEnd" | "inEnd" => "insideEnd",
        "insideBase" | "inBase" => "insideBase",
        "outsideEnd" | "outEnd" => "outsideEnd",
        "bestFit" => "bestFit",
        "left" | "l" => "left",
        "right" | "r" => "right",
        "above" | "t" => "above",
        "below" | "b" => "below",
        _ => return None,
    })
}

/// The DrawingML value for a model data-label position, accepting either spelling.
pub(crate) fn label_position_to_xml(value: &str) -> Option<&'static str> {
    Some(match value {
        "center" | "ctr" => "ctr",
        "insideEnd" | "inEnd" => "inEnd",
        "insideBase" | "inBase" => "inBase",
        "outsideEnd" | "outEnd" => "outEnd",
        "bestFit" => "bestFit",
        "left" | "l" => "l",
        "right" | "r" => "r",
        "above" | "top" | "t" => "t",
        "below" | "bottom" | "b" => "b",
        _ => return None,
    })
}

/// Whether a chart group's `c:dLbls` shows any label: one of its show flags is on and it is not
/// deleted. An empty `dLbls` shows none.
fn d_lbls_shows(dl: &El) -> bool {
    const FLAGS: [&str; 5] = ["showVal", "showCatName", "showSerName", "showPercent", "showBubbleSize"];
    !dl.child("delete").is_some_and(|e| e.flag("val", true)) && FLAGS.iter().any(|name| dl.child(name).is_some_and(|e| e.flag("val", true)))
}

/// Whether any chart group's native `c:dLbls` shows labels.
fn native_data_labels(plot: &El) -> bool {
    plot.children.iter().filter(|g| group_kind(g).is_some()).filter_map(|g| g.child("dLbls")).any(d_lbls_shows)
}

/// What a native `c:numFmt` says about the stored number-format override: nothing (keep it),
/// an explicit link back to the source (`sourceLinked="1"`, clear it), or an unlinked format
/// code (replace it).
pub(crate) enum NativeNumberFormat<'a> {
    Unstated,
    Linked,
    Code(&'a str),
}

/// Classifies a native `c:numFmt`. An absent element, an omitted `sourceLinked` attribute, and
/// a linked element with no code all keep any stored extension override; an explicit
/// `sourceLinked="1"` clears it, and an unlinked format code replaces it.
pub(crate) fn native_number_format(num_fmt: Option<&El>) -> NativeNumberFormat<'_> {
    let Some(num_fmt) = num_fmt else { return NativeNumberFormat::Unstated };
    match num_fmt.attr("sourceLinked").map(str::trim) {
        Some("1" | "true") => NativeNumberFormat::Linked,
        Some("0" | "false") => {
            num_fmt.attr("formatCode").filter(|code| !code.is_empty()).map_or(NativeNumberFormat::Unstated, NativeNumberFormat::Code)
        }
        _ => NativeNumberFormat::Unstated,
    }
}

/// One native `c:dLbl` block plus whether its `c:numFmt` explicitly relinked the point to the
/// source (which clears a stored point override instead of leaving it in place).
struct NativePointLabel {
    label: gridcraft_model::ChartPointLabels,
    linked_number_format: bool,
    text_effects: bool,
    fill_effects: bool,
}

/// Reads the `c:dLbl` overrides of one `c:dLbls` block into the format's point map. A series'
/// own block overlays the chart group's, being the more specific statement for that point.
fn read_point_labels(points: &mut std::collections::BTreeMap<u16, NativePointLabel>, dl: &El, pictures: PictureLookup<'_>, theme: &Theme) {
    for d in dl.children.iter().filter(|e| e.name == "dLbl") {
        let Some(index) = d.child_val("idx").and_then(|v| v.parse::<u16>().ok()) else { continue };
        let flag = |name: &str| d.child(name).map(|e| e.flag("val", true));
        let mut label = gridcraft_model::ChartPointLabels {
            delete: d.child("delete").is_some_and(|e| e.flag("val", true)),
            show_value: flag("showVal"),
            show_series_name: flag("showSerName"),
            show_category_name: flag("showCatName"),
            show_percentage: flag("showPercent"),
            show_legend_key: flag("showLegendKey"),
            position: d.child_val("dLblPos").and_then(label_position_to_model).map(str::to_string),
            number_format: None,
            number_format_linked: false,
            fill: Default::default(),
            text: Default::default(),
        };
        let mut linked_number_format = false;
        match native_number_format(d.child("numFmt")) {
            NativeNumberFormat::Code(code) => label.number_format = Some(code.to_string()),
            NativeNumberFormat::Linked => linked_number_format = true,
            NativeNumberFormat::Unstated => {}
        }
        let fill_effects = d.path(&["spPr", "effectLst"]).is_some();
        merge_native_surface_with(&mut label.fill, d.child("spPr"), pictures, theme);
        label.text = text_props_from_part_with(d, pictures, theme);
        let text_effects = part_states_effects(d);
        points.insert(index, NativePointLabel { label, linked_number_format, text_effects, fill_effects });
    }
}

/// Reads chart-group data-label options into the format. Only a `dLbls` that shows labels
/// speaks for the group options; native series blocks are returned keyed by model position.
fn read_data_label_options(
    format: &mut gridcraft_model::ChartFormat,
    plot: &El,
    series: &mut [Series],
    pictures: PictureLookup<'_>,
    theme: &Theme,
) -> std::collections::BTreeMap<usize, (gridcraft_model::ChartDataLabels, bool)> {
    let groups: Vec<&El> = plot.children.iter().filter(|g| group_kind(g).is_some()).collect();
    // The first group whose `dLbls` actually shows labels speaks for the options; a later group
    // can be the visible one when an earlier chart group deletes or hides its labels.
    let options_group = groups.iter().position(|g| g.child("dLbls").is_some_and(d_lbls_shows));
    let group = options_group.and_then(|i| groups.get(i)).and_then(|g| g.child("dLbls"));
    // Point overrides belong to the group that states them: a deletion in a column group must
    // not hide the same point in a line group. When the chart-wide options block is kept, the
    // options group's own points stay chart-wide (merged with the stored point overrides);
    // otherwise — or for another group's points — they are stored against the member series.
    // Members are recorded by their ordinal among the plot's `c:ser` elements, the same order
    // `xml_series` is built in, so each maps to the model position `read_series_formats` uses.
    let mut group_points: Vec<(bool, Vec<usize>, std::collections::BTreeMap<u16, NativePointLabel>)> = Vec::new();
    let mut member_ordinal = 0usize;
    for (index, g) in groups.iter().enumerate() {
        let members: Vec<usize> = {
            let count = g.kids("ser").count();
            let range = member_ordinal..member_ordinal + count;
            member_ordinal += count;
            range.collect()
        };
        if let Some(dl) = g.child("dLbls") {
            let mut points = std::collections::BTreeMap::new();
            read_point_labels(&mut points, dl, pictures, theme);
            if !points.is_empty() {
                group_points.push((Some(index) == options_group, members, points));
            }
        }
    }
    // `c:ser/c:dLbls` belongs to one series. Keying all of its points by index in the group map
    // would make a deleted point in series A delete the same point in series B.
    let xml_series: Vec<&El> = groups.iter().flat_map(|g| g.kids("ser")).collect();
    let orders: Option<Vec<u32>> = xml_series
        .iter()
        .map(|ser| ser.child_val("order").and_then(|v| v.parse::<u32>().ok()))
        .collect::<Option<_>>()
        .filter(|_| xml_series.len() == series.len());
    let model_index = |ordinal: usize| match &orders {
        Some(orders) => {
            let key = orders[ordinal];
            orders.iter().enumerate().filter(|(j, k)| **k < key || (**k == key && *j < ordinal)).count()
        }
        None => ordinal,
    };
    let mut native_labels: std::collections::BTreeMap<usize, (gridcraft_model::ChartDataLabels, bool)> = std::collections::BTreeMap::new();
    for (ordinal, ser) in xml_series.iter().enumerate() {
        let Some(dl) = ser.child("dLbls") else { continue };
        let mut series_points = std::collections::BTreeMap::new();
        read_point_labels(&mut series_points, dl, pictures, theme);
        let flag = |name: &str| dl.child(name).map(|e| e.flag("val", true));
        let has_content = ["showVal", "showSerName", "showCatName", "showPercent", "showLegendKey"].iter().any(|name| dl.child(name).is_some());
        let number_format = native_number_format(dl.child("numFmt"));
        let native_text = text_props_from_part_with(dl, pictures, theme);
        let native_text_effects = part_states_effects(dl);
        if series_points.is_empty()
            && !has_content
            && matches!(number_format, NativeNumberFormat::Unstated)
            && !text_has_props(&native_text)
            && !native_text_effects
        {
            continue;
        }
        let native_idx = ser.child_val("idx").and_then(|value| value.parse::<usize>().ok());
        let existing = native_idx.and_then(|idx| format.series.get(&idx));
        let mut block = existing.and_then(|style| style.data_labels.clone()).unwrap_or_default();
        let mut inherit = existing.is_some_and(|style| style.data_labels_inherit);
        // The number format applies independently of the content flags: a series that states
        // only `numFmt` keeps inheriting the group's content.
        match number_format {
            NativeNumberFormat::Code(code) => {
                block.number_format = Some(code.to_string());
                block.number_format_linked = false;
            }
            NativeNumberFormat::Linked => {
                block.number_format = None;
                block.number_format_linked = true;
            }
            NativeNumberFormat::Unstated => {}
        }
        if text_has_props(&native_text) {
            merge_text_props(&mut block.text, &native_text);
        }
        if native_text_effects {
            block.text.effects = native_text.effects.clone();
        }
        if has_content {
            // A series that states its own content flags overrides the group; absent flags keep
            // what the block already had (or the default for a newly created block).
            if let Some(value) = flag("showVal") {
                block.show_value = value;
            }
            if let Some(value) = flag("showSerName") {
                block.show_series_name = value;
            }
            if let Some(value) = flag("showCatName") {
                block.show_category_name = value;
            }
            if let Some(value) = flag("showPercent") {
                block.show_percentage = value;
            }
            if let Some(value) = flag("showLegendKey") {
                block.show_legend_key = value;
            }
            inherit = false;
        } else if existing.and_then(|style| style.data_labels.as_ref()).is_none() {
            // A block with only `c:dLbl` children (or a `numFmt`) inherited the group content:
            // keep the override series-local and leave the content to the chart-wide options.
            inherit = true;
        }
        for (point_index, native) in series_points {
            let merged = merge_point_labels(block.points.get(&point_index), &native);
            block.points.insert(point_index, merged);
        }
        native_labels.insert(model_index(ordinal), (block, inherit));
    }
    if group.is_none() && group_points.is_empty() {
        return native_labels;
    }
    let mut options = format.data_label_options.take().unwrap_or_default();
    if let Some(dl) = group {
        let flag = |name: &str| dl.child(name).map(|e| e.flag("val", true));
        if let Some(value) = flag("showVal") {
            options.show_value = value;
        }
        if let Some(value) = flag("showSerName") {
            options.show_series_name = value;
        }
        if let Some(value) = flag("showCatName") {
            options.show_category_name = value;
        }
        if let Some(value) = flag("showPercent") {
            options.show_percentage = value;
        }
        if let Some(value) = flag("showLegendKey") {
            options.show_legend_key = value;
        }
        if let Some(separator) = dl.child("separator") {
            options.separator = Some(separator.text.clone());
        }
        if let Some(position) = dl.child_val("dLblPos").and_then(label_position_to_model) {
            options.position = Some(position.to_string());
        }
        match native_number_format(dl.child("numFmt")) {
            NativeNumberFormat::Code(code) => {
                options.number_format = Some(code.to_string());
                options.number_format_linked = false;
            }
            NativeNumberFormat::Linked => {
                options.number_format = None;
                options.number_format_linked = true;
            }
            NativeNumberFormat::Unstated => {}
        }
        merge_native_surface_with(&mut options.fill, dl.child("spPr"), pictures, theme);
        // Native `dLbls` text belongs to the chart-wide role (`merge_native_text` reads it there).
        // An empty native effect list is left for that ownership-aware merge, which clears the
        // layer that owns the effects instead of unconditionally clearing the options layer.
    }
    apply_group_points(group_points, &mut options, &mut native_labels, &model_index);
    format.data_label_options = (!options.is_default()).then_some(options);
    native_labels
}

/// Places each group's `dLbls` point overrides: a retained chart-wide block owns the options
/// group's points (merged with the stored overrides, so an explicit source link clears a stored
/// number format there); other groups' points — and every point when the block is dropped as
/// default — move to the group's member series at their model position.
fn apply_group_points(
    group_points: Vec<(bool, Vec<usize>, std::collections::BTreeMap<u16, NativePointLabel>)>,
    options: &mut gridcraft_model::ChartDataLabels,
    native_labels: &mut std::collections::BTreeMap<usize, (gridcraft_model::ChartDataLabels, bool)>,
    model_index: &dyn Fn(usize) -> usize,
) {
    let keep_options = !options.is_default();
    for (is_options_group, members, points) in group_points {
        if is_options_group && keep_options {
            for (point_index, native) in &points {
                let merged = merge_point_labels(options.points.get(point_index), native);
                options.points.insert(*point_index, merged);
            }
            continue;
        }
        for ordinal in members {
            let index = model_index(ordinal);
            let (block, _) = native_labels.entry(index).or_insert_with(|| (gridcraft_model::ChartDataLabels::default(), true));
            for (point_index, native) in &points {
                // A series-specific point override is more specific and was already merged.
                if !block.points.contains_key(point_index) {
                    let merged = merge_point_labels(block.points.get(point_index), native);
                    block.points.insert(*point_index, merged);
                }
            }
        }
    }
}

/// Overlays one native axis's explicit options over the extension's stored axis options.
fn read_axis_options(format: &mut gridcraft_model::ChartFormat, a: &El, x: bool, _pictures: PictureLookup<'_>, theme: &Theme) {
    let options = if x { &mut format.x_axis } else { &mut format.y_axis };
    if let Some(scale) = a.child("scaling") {
        options.minimum = scale.child_val("min").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()).or(options.minimum);
        options.maximum = scale.child_val("max").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()).or(options.maximum);
        if let Some(orientation) = scale.child_val("orientation") {
            options.reversed = orientation == "maxMin";
        }
        if scale.child("logBase").is_some() {
            options.logarithmic = true;
        }
    }
    options.major_unit = a.child_val("majorUnit").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0).or(options.major_unit);
    if let Some(v) = a.child_val("majorTickMark") {
        options.major_tick = if matches!(v, "in" | "out" | "cross") { Some(v.to_string()) } else { None };
    }
    if let Some(v) = a.child_val("minorTickMark") {
        options.minor_tick = if matches!(v, "in" | "out" | "cross") { Some(v.to_string()) } else { None };
    }
    options.minor_unit = a.child_val("minorUnit").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0).or(options.minor_unit);
    if let Some(units) = a.child("dispUnits") {
        options.display_unit = builtin_unit_value(units.child_val("builtInUnit"))
            .or_else(|| units.child_val("custUnit").and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0));
        options.display_unit_label = units.child("dispUnitsLbl").is_some();
    }
    // The extension is a fallback: only what a native `a:ln` states replaces the stored axis line.
    if let Some(ln) = a.path(&["spPr", "ln"]) {
        if ln.child("noFill").is_some() {
            // `noFill` hides the line without changing its colour: keep the stored colour.
            options.line.width = Some(0.0);
        } else {
            // Only what the native `a:ln` explicitly states replaces the stored stroke; the
            // default grey stroke itself normalizes back to no stored colour override.
            if let Some(fill) = ln.child("solidFill") {
                options.line.color = read_rgba(fill, theme).filter(|color| *color != [217, 217, 217, 255]);
            }
            if let Some(width) = ln.attr("w").and_then(|value| value.parse::<f32>().ok()) {
                options.line.width = Some(width / 12700.0);
            }
        }
    }
    if let Some(num_fmt) = a.child("numFmt") {
        // Excel also writes `sourceLinked="false"`; only an omitted/true link is inherited.
        options.number_format = (!num_fmt.flag("sourceLinked", true)).then(|| num_fmt.attr("formatCode")).flatten().map(str::to_string);
    }
}

/// The native gridline stroke, assigned by the axis' drawn position (bottom/top → vertical).
fn read_gridline_stroke(format: &mut gridcraft_model::ChartFormat, a: &El, bottom: bool, _pictures: PictureLookup<'_>, theme: &Theme) {
    let Some(grid) = a.child("majorGridlines") else { return };
    let Some(ln) = grid.path(&["spPr", "ln"]) else { return };
    let target = if bottom { &mut format.vertical_gridline } else { &mut format.horizontal_gridline };
    if ln.child("noFill").is_some() {
        // `noFill` hides the gridline without changing its colour: keep the stored colour.
        target.width = Some(0.0);
        return;
    }
    // An explicitly stated value replaces the stored stroke even when it equals the default;
    // the default grey/1 pt stroke itself normalizes back to no stored override.
    if let Some(fill) = ln.child("solidFill") {
        target.color = read_rgba(fill, theme).filter(|color| *color != [217, 217, 217, 255]);
    }
    if let Some(width) = ln.attr("w").and_then(|value| value.parse::<f32>().ok()) {
        let width = width / 12700.0;
        target.width = (width != 1.0).then_some(width);
    }
}

/// The divisor of a DrawingML built-in display unit (`thousands` → 1000).
fn builtin_unit_value(unit: Option<&str>) -> Option<f64> {
    Some(match unit? {
        "hundreds" => 100.0,
        "thousands" => 1_000.0,
        "tenThousands" => 10_000.0,
        "hundredThousands" => 100_000.0,
        "millions" => 1_000_000.0,
        "tenMillions" => 10_000_000.0,
        "hundredMillions" => 100_000_000.0,
        "billions" => 1_000_000_000.0,
        "trillions" => 1_000_000_000_000.0,
        _ => return None,
    })
}

/// The DrawingML built-in name for a divisor, so the writer prefers it over a custom unit.
fn builtin_unit_name(value: f64) -> Option<&'static str> {
    Some(match value {
        100.0 => "hundreds",
        1_000.0 => "thousands",
        10_000.0 => "tenThousands",
        100_000.0 => "hundredThousands",
        1_000_000.0 => "millions",
        10_000_000.0 => "tenMillions",
        100_000_000.0 => "hundredMillions",
        1_000_000_000.0 => "billions",
        1_000_000_000_000.0 => "trillions",
        _ => return None,
    })
}

/// Fills series properties the native XML does not state from the extension's stored style.
fn merge_stored_series(spec: &mut gridcraft_model::ChartSeriesFormat, custom: &gridcraft_model::ChartSeriesFormat, ser: &El, bar_area: bool) {
    // `read_data_label_options` already merged the native `c:ser/c:dLbls` into the stored block
    // (with `data_labels_inherit` distinguishing point-only blocks); carry it to the rebuilt spec.
    spec.data_labels = custom.data_labels.clone();
    spec.data_labels_inherit = custom.data_labels_inherit;
    let sp = ser.child("spPr");
    if sp.is_none_or(|p| p.child("effectLst").is_none()) {
        spec.effects = custom.effects.clone();
    }
    let native_fill = sp.is_some_and(|p| {
        p.child("solidFill").is_some()
            || p.child("noFill").is_some()
            || p.child("gradFill").is_some()
            || p.child("pattFill").is_some()
            || p.child("blipFill").is_some()
    });
    // The base colour is an extension-only record: keep it through a native-fill overlay.
    spec.base_fill_color = custom.base_fill_color;
    if !native_fill {
        spec.fill_color = custom.fill_color;
        spec.gradient = custom.gradient.clone();
        spec.pattern = custom.pattern.clone();
        spec.picture = custom.picture.clone();
    }
    match ser.path(&["spPr", "ln"]) {
        None => {
            spec.line_color = custom.line_color;
            spec.line_width = custom.line_width;
            spec.border_width = custom.border_width;
            spec.no_line = custom.no_line;
            spec.dashed = custom.dashed;
        }
        Some(line) => {
            if line.child("solidFill").is_none() && line.child("noFill").is_none() {
                spec.line_color = custom.line_color;
            }
            if line.attr("w").is_none() {
                if bar_area {
                    spec.border_width = custom.border_width;
                } else {
                    spec.line_width = custom.line_width;
                }
            }
        }
    }
    merge_stored_marker(spec, custom, ser.child("marker"));
    if ser.child("smooth").is_none() {
        spec.smooth = custom.smooth;
    }
}

/// Fills marker properties the native `<c:marker>` does not state from the stored style.
fn merge_stored_marker(spec: &mut gridcraft_model::ChartSeriesFormat, custom: &gridcraft_model::ChartSeriesFormat, marker: Option<&El>) {
    let Some(mark) = marker else {
        spec.marker = custom.marker.clone();
        spec.marker_size = custom.marker_size;
        spec.marker_no_fill = custom.marker_no_fill;
        spec.marker_fill = custom.marker_fill;
        spec.marker_border_color = custom.marker_border_color;
        spec.marker_border_width = custom.marker_border_width;
        return;
    };
    if mark.child("symbol").is_none() {
        spec.marker = custom.marker.clone();
    }
    if mark.child("size").is_none() {
        spec.marker_size = custom.marker_size;
    }
    let Some(msp) = mark.child("spPr") else {
        spec.marker_no_fill = custom.marker_no_fill;
        spec.marker_fill = custom.marker_fill;
        spec.marker_border_color = custom.marker_border_color;
        spec.marker_border_width = custom.marker_border_width;
        return;
    };
    if msp.child("solidFill").is_none() && msp.child("noFill").is_none() {
        spec.marker_no_fill = custom.marker_no_fill;
        spec.marker_fill = custom.marker_fill;
    }
    let Some(mln) = msp.child("ln") else {
        spec.marker_border_color = custom.marker_border_color;
        spec.marker_border_width = custom.marker_border_width;
        return;
    };
    if mln.child("solidFill").is_none() && mln.child("noFill").is_none() {
        spec.marker_border_color = custom.marker_border_color;
    }
    if mln.attr("w").is_none() {
        spec.marker_border_width = custom.marker_border_width;
    }
}

/// The RGBA of a native `a:solidFill`, resolving its colour choices (`srgbClr`, `schemeClr`,
/// `sysClr`) against `theme`, applying `a:lumMod`/`a:lumOff` like the gradient stops, and keeping
/// the colour's own `a:alpha`.
fn read_rgba(fill: &El, theme: &Theme) -> Option<[u8; 4]> {
    let color = ["srgbClr", "schemeClr", "sysClr"].iter().find_map(|tag| fill.child(tag));
    let [r, g, b] = dml_color(fill)?.resolve(theme)?;
    let modifier = |name: &str, default: f32| {
        color.and_then(|color| color.child_val(name)).and_then(|v| v.parse::<f32>().ok()).map(|value| value / 100_000.0).unwrap_or(default)
    };
    let lum_mod = modifier("lumMod", 1.0).clamp(0.0, 4.0);
    let lum_off = modifier("lumOff", 0.0).clamp(-1.0, 1.0);
    let [r, g, b] = shade_rgb([r, g, b], lum_mod, lum_off);
    let alpha = color.and_then(|color| color.child_val("alpha")).and_then(|v| v.parse::<f32>().ok()).unwrap_or(100000.0).clamp(0.0, 100000.0);
    Some([r, g, b, (alpha * 255.0 / 100000.0).round() as u8])
}

/// One `a:pattFill` colour child: any supported DrawingML colour resolved against the default
/// theme, keeping the colour's own alpha. Absent or unsupported, the caller's default applies.
fn pattern_colour(fill: &El, name: &str) -> Option<[u8; 4]> {
    let holder = fill.child(name)?;
    let rgb = dml_color(holder)?.resolve(&Default::default())?;
    let alpha = ["srgbClr", "schemeClr", "sysClr"]
        .iter()
        .find_map(|tag| holder.child(tag))
        .and_then(|color| color.child_val("alpha"))
        .and_then(|value| value.parse::<f32>().ok())
        .unwrap_or(100000.0)
        .clamp(0.0, 100000.0);
    Some([rgb[0], rgb[1], rgb[2], (alpha * 255.0 / 100000.0).round() as u8])
}

/// An `a:pattFill`: its `prst` and its foreground/background colours. A preset outside
/// [`gridcraft_model::PATTERN_PRESETS`] reads as absent; a missing colour keeps the default.
fn read_pattern(fill: &El) -> Option<ChartPattern> {
    let preset = fill.attr("prst")?.to_string();
    let fallback = ChartPattern::default();
    let foreground = pattern_colour(fill, "fgClr").unwrap_or(fallback.foreground);
    let background = pattern_colour(fill, "bgClr").unwrap_or(fallback.background);
    ChartPattern { preset, foreground, background }.sanitized()
}

/// One `a:gs` gradient stop: its position in permille, colour, and optional 0–100 opacity.
fn read_gradient_stop(gs: &El) -> Option<ChartGradientStop> {
    let pos = gs.attr_u32("pos")?;
    let color = ["srgbClr", "schemeClr", "sysClr"].iter().find_map(|tag| gs.child(tag))?;
    let rgb = crate::drawing::dml_color(gs)?.resolve(&Default::default())?;
    // Shade modifiers are part of the stop colour: apply them before storing the RGB.
    let modifier = |name: &str, default: f32| {
        color.child_val(name).and_then(|value| value.parse::<f32>().ok()).map(|value| value / 100_000.0).unwrap_or(default)
    };
    let lum_mod = modifier("lumMod", 1.0).clamp(0.0, 4.0);
    let lum_off = modifier("lumOff", 0.0).clamp(-1.0, 1.0);
    let rgb = shade_rgb(rgb, lum_mod, lum_off);
    let alpha = color.child_val("alpha").and_then(|value| value.parse::<f32>().ok()).map(|value| (value / 1000.0).round().clamp(0.0, 100.0) as u8);
    // `a:gs@pos` is in 1000ths of a percent; the model keeps permille.
    // Clamp before the rounding offset: a hostile `4294967295` position overflows `pos + 50`.
    let pos = ((pos.min(100_000) + 50) / 100).min(1000) as u16;
    Some(ChartGradientStop { pos, color: [rgb[0], rgb[1], rgb[2], 255], alpha })
}

/// Apply DrawingML luminance modulation and offset in HSL's luminance channel.
pub(crate) fn shade_rgb(rgb: [u8; 3], lum_mod: f32, lum_off: f32) -> [u8; 3] {
    let r = rgb[0] as f32 / 255.0;
    let g = rgb[1] as f32 / 255.0;
    let b = rgb[2] as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lightness = (max + min) / 2.0;
    let delta = max - min;
    let saturation = if delta == 0.0 { 0.0 } else { delta / (1.0 - (2.0 * lightness - 1.0).abs()) };
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let lightness = (lightness * lum_mod + lum_off).clamp(0.0, 1.0);
    let channel = |n: f32| {
        let k = (n + hue / 30.0) % 12.0;
        let a = saturation * lightness.min(1.0 - lightness);
        let value = lightness - a * (-1.0f32).max((k - 3.0).min(9.0 - k).min(1.0));
        (value * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [channel(0.0), channel(8.0), channel(4.0)]
}
/// An `a:gradFill`: its stops and either a linear angle or a path shape. A gradient with fewer
/// than two usable stops reads as absent.
fn read_gradient(fill: &El) -> Option<ChartGradient> {
    let stops: Vec<ChartGradientStop> = fill.child("gsLst")?.kids("gs").filter_map(read_gradient_stop).collect();
    let angle = fill.child("lin").and_then(|lin| lin.attr("ang")).and_then(|ang| ang.parse::<f64>().ok()).map(|ang| (ang / 60000.0) as f32);
    let path = fill.child("path").and_then(|path| path.attr("path")).and_then(|path| match path {
        "linear" => Some(ChartGradientPath::Linear),
        "circle" => Some(ChartGradientPath::Circle),
        "rect" => Some(ChartGradientPath::Rect),
        "shape" => Some(ChartGradientPath::Shape),
        _ => None,
    });
    ChartGradient { stops, angle, path }.sanitized()
}

/// Marker symbols a point override may state, in the model's spelling.
const POINT_MARKERS: [&str; 9] = ["none", "circle", "square", "diamond", "triangle", "cross", "plus", "star", "dash"];
/// Most per-point overrides kept per series (Excel emits one `c:dPt` per formatted point).
const MAX_POINT_FORMATS: usize = 1024;

fn read_point_marker(marker: &El) -> Option<String> {
    match marker.child_val("symbol")? {
        "x" => Some("cross".into()),
        value if POINT_MARKERS.contains(&value) => Some(value.into()),
        _ => None,
    }
}

/// The point's `spPr` fill (solid or gradient), line and `marker`; `None` when it states
/// nothing the model keeps.
fn read_point_format(d: &El, theme: &Theme) -> Option<gridcraft_model::ChartPointFormat> {
    let sp = d.child("spPr");
    let ln = sp.and_then(|sp| sp.child("ln"));
    let marker = d.child("marker");
    // One fill slot, in precedence order: `noFill`, a pattern, a gradient, then a solid fill.
    let (fill_color, gradient, pattern) = match sp {
        Some(sp) => {
            if sp.child("noFill").is_some() {
                // Transparent, not automatic: the writer keeps the 0-alpha solid, so the point
                // stays unfilled instead of picking up the series or accent fill.
                (Some([0, 0, 0, 0]), None, None)
            } else if let Some(pattern) = sp.child("pattFill").and_then(read_pattern) {
                (None, None, Some(pattern))
            } else if let Some(gradient) = sp.child("gradFill").and_then(read_gradient) {
                (None, Some(gradient), None)
            } else {
                (sp.child("solidFill").and_then(|fill| read_rgba(fill, theme)), None, None)
            }
        }
        None => (None, None, None),
    };
    let point = gridcraft_model::ChartPointFormat {
        fill_color,
        gradient,
        pattern,
        line_color: ln.and_then(|ln| ln.child("solidFill")).and_then(|fill| read_rgba(fill, theme)),
        line_width: ln.and_then(|ln| {
            if ln.child("noFill").is_some() { Some(0.0) } else { ln.attr("w").and_then(|w| w.parse::<f32>().ok()).map(|w| w / 12700.0) }
        }),
        marker: marker.and_then(read_point_marker),
        marker_size: marker.and_then(|m| m.child_val("size")).and_then(|size| size.parse::<f32>().ok()),
    };
    (point != gridcraft_model::ChartPointFormat::default()).then_some(point)
}

/// Number of data points a series' cached categories or values state, bounding `c:dPt` indices.
fn point_count(ser: &El) -> Option<u32> {
    ["val", "yVal", "cat", "xVal"].into_iter().find_map(|tag| {
        let data = ser.child(tag)?;
        ["numRef", "strRef", "numLit", "strLit", "multiLvlStrRef"].into_iter().find_map(|kind| {
            let source = data.child(kind)?;
            let cache = source.child("numCache").or_else(|| source.child("strCache")).or_else(|| source.child("multiLvlStrCache")).unwrap_or(source);
            cache.child("ptCount")?.attr_u32("val")
        })
    })
}

/// The series' `<c:dPt>` overrides by point index: out-of-range indices and repeats are ignored
/// (the first entry for an index wins) and at most [`MAX_POINT_FORMATS`] are kept.
fn read_point_formats(ser: &El, count: Option<u32>, theme: &Theme) -> std::collections::BTreeMap<u16, gridcraft_model::ChartPointFormat> {
    let mut points = std::collections::BTreeMap::new();
    for d in ser.kids("dPt") {
        let Some(index) = d.child("idx").and_then(|idx| idx.attr_u32("val")) else { continue };
        if count.is_some_and(|count| index >= count) {
            continue;
        }
        let Ok(index) = u16::try_from(index) else { continue };
        if points.contains_key(&index) || points.len() >= MAX_POINT_FORMATS {
            continue;
        }
        if let Some(point) = read_point_format(d, theme) {
            points.insert(index, point);
        }
    }
    points
}

/// Overlays a native point-label block on its stored extension counterpart: a native delete
/// keeps the stored formatting so clearing the delete restores it. Properties native XML cannot
/// state (a typeface `name`) keep the stored value; native properties state over it.
fn merge_point_labels(stored: Option<&gridcraft_model::ChartPointLabels>, native: &NativePointLabel) -> gridcraft_model::ChartPointLabels {
    let mut merged = stored.cloned().unwrap_or_default();
    if native.label.delete {
        merged.delete = true;
        return merged;
    }
    merged.delete = false;
    if native.label.show_value.is_some() {
        merged.show_value = native.label.show_value;
    }
    if native.label.show_series_name.is_some() {
        merged.show_series_name = native.label.show_series_name;
    }
    if native.label.show_category_name.is_some() {
        merged.show_category_name = native.label.show_category_name;
    }
    if native.label.show_percentage.is_some() {
        merged.show_percentage = native.label.show_percentage;
    }
    if native.label.show_legend_key.is_some() {
        merged.show_legend_key = native.label.show_legend_key;
    }
    if native.label.position.is_some() {
        merged.position = native.label.position.clone();
    }
    if native.label.number_format.is_some() {
        merged.number_format = native.label.number_format.clone();
        merged.number_format_linked = false;
    } else if native.linked_number_format {
        merged.number_format = None;
        merged.number_format_linked = true;
    }
    if native.label.fill != Default::default() {
        merged.fill = native.label.fill.clone();
    }
    if native.fill_effects {
        merged.fill.effects = native.label.fill.effects.clone();
    }
    if native.label.text != Default::default() {
        merge_text_props(&mut merged.text, &native.label.text);
    }
    if native.text_effects {
        merged.text.effects = native.label.text.effects.clone();
    }
    merged
}

/// A native point override over its stored extension counterpart, property by property.
fn merge_native_point(
    native: &gridcraft_model::ChartPointFormat,
    custom: Option<&gridcraft_model::ChartPointFormat>,
) -> gridcraft_model::ChartPointFormat {
    let mut point = custom.cloned().unwrap_or_default();
    if let Some(pattern) = &native.pattern {
        point.pattern = Some(pattern.clone());
        point.gradient = None;
        point.fill_color = None;
    } else if native.gradient.is_some() {
        point.gradient = native.gradient.clone();
        point.pattern = None;
        point.fill_color = None;
    } else if native.fill_color.is_some() {
        point.fill_color = native.fill_color;
        point.gradient = None;
        point.pattern = None;
    }
    if native.line_color.is_some() {
        point.line_color = native.line_color;
    }
    if native.line_width.is_some() {
        point.line_width = native.line_width;
    }
    if native.marker.is_some() {
        point.marker = native.marker.clone();
    }
    if native.marker_size.is_some() {
        point.marker_size = native.marker_size;
    }
    point
}

/// The series' native point overrides merged over the stored extension's, property by property.
fn read_series_points(
    ser: &El,
    custom: Option<&gridcraft_model::ChartSeriesFormat>,
    theme: &Theme,
) -> std::collections::BTreeMap<u16, gridcraft_model::ChartPointFormat> {
    let mut points = custom.map(|style| style.points.clone()).unwrap_or_default();
    for (index, native) in read_point_formats(ser, point_count(ser), theme) {
        let merged = merge_native_point(&native, points.get(&index));
        points.insert(index, merged);
    }
    points
}

/// Explicit text properties of an `a:defRPr` / `a:rPr`: size in points, weight, italics,
/// capitals and the fill's colour, gradient, pattern or picture. Absent properties stay unset.
fn read_text_props(rpr: &El, pictures: PictureLookup<'_>, theme: &Theme) -> gridcraft_model::ChartTextFormat {
    let flag = |name: &str| rpr.attr(name).map(|v| matches!(v.trim(), "1" | "true"));
    // One fill slot: a picture wins over a pattern, which wins over a gradient and a solid fill.
    let picture = read_picture_fill(rpr.child("blipFill"), pictures);
    let pattern = if picture.is_some() { None } else { rpr.child("pattFill").and_then(read_pattern) };
    let gradient = if picture.is_some() || pattern.is_some() { None } else { rpr.child("gradFill").and_then(read_gradient) };
    let color = if picture.is_some() || pattern.is_some() || gradient.is_some() {
        None
    } else {
        // A native `a:noFill` is an explicit transparent fill, not an omitted property.
        rpr.child("solidFill").and_then(|fill| read_rgba(fill, theme)).or_else(|| rpr.child("noFill").is_some().then_some([0, 0, 0, 0]))
    };
    gridcraft_model::ChartTextFormat {
        name: None,
        size: rpr.attr_f64("sz").map(|v| (v / 100.0) as f32).filter(|v| (1.0..=400.0).contains(v)),
        bold: flag("b"),
        italic: flag("i"),
        caps: rpr.attr("cap").map(|value| value == "all"),
        color,
        gradient,
        pattern,
        picture,
        effects: read_effects(rpr.child("effectLst")),
        // The stored extension carries an explicit local fill choice; native `a:rPr` only states
        // the resulting fill, which an Automatic role also inherits.
        fill_choice: None,
    }
}

/// A part's own text properties: its rich text's first run, then the rich paragraph's defaults,
/// then the part's `c:txPr`. The nearest explicit value of each property wins.
pub(crate) fn text_props_from_part(part: &El, theme: &Theme) -> gridcraft_model::ChartTextFormat {
    text_props_from_part_with(part, None, theme)
}

pub(crate) fn text_props_from_part_with(part: &El, pictures: PictureLookup<'_>, theme: &Theme) -> gridcraft_model::ChartTextFormat {
    let mut text = gridcraft_model::ChartTextFormat::default();
    let txpr = if part.name == "txPr" { Some(part) } else { part.child("txPr") };
    let layers = [
        part.path(&["tx", "rich", "p", "r", "rPr"]),
        part.path(&["tx", "rich", "p", "pPr", "defRPr"]),
        txpr.and_then(|t| t.path(&["p", "pPr", "defRPr"])),
    ];
    let mut fill_seen = false;
    let mut effects_seen = false;
    for rpr in layers.into_iter().flatten() {
        let native = read_text_props(rpr, pictures, theme);
        text.size = text.size.or(native.size);
        text.bold = text.bold.or(native.bold);
        text.italic = text.italic.or(native.italic);
        text.caps = text.caps.or(native.caps);
        // A picture, a solid fill, a gradient, and a pattern are one choice: the nearest layer
        // that states any of them wins.
        if !fill_seen
            && (rpr.child("solidFill").is_some()
                || rpr.child("gradFill").is_some()
                || rpr.child("pattFill").is_some()
                || rpr.child("blipFill").is_some()
                || rpr.child("noFill").is_some())
        {
            text.color = native.color;
            text.gradient = native.gradient;
            text.pattern = native.pattern;
            text.picture = native.picture;
            fill_seen = true;
        }
        if !effects_seen && rpr.child("effectLst").is_some() {
            text.effects = native.effects;
            effects_seen = true;
        }
    }
    text
}

/// Overlays a part's explicit native text properties over the extension's stored role.
pub(crate) fn merge_text_props(target: &mut gridcraft_model::ChartTextFormat, native: &gridcraft_model::ChartTextFormat) {
    if native.name.is_some() {
        target.name = native.name.clone();
    }
    if native.size.is_some() {
        target.size = native.size;
    }
    if native.bold.is_some() {
        target.bold = native.bold;
    }
    if native.italic.is_some() {
        target.italic = native.italic;
    }
    if native.caps.is_some() {
        target.caps = native.caps;
    }
    // A native fill replaces the stored fill. When the stored block carries an explicit
    // `fill_choice`, keep its discriminator in step with the new fill kind: a stale Solid choice
    // would suppress an imported pattern/picture, and a stale No Fill would hide a native solid.
    // Without a stored choice the fill stays Automatic.
    if native.picture.is_some() {
        target.picture = native.picture.clone();
        target.pattern = None;
        target.gradient = None;
        target.color = None;
        if target.fill_choice.is_some() {
            target.fill_choice = None;
        }
    } else if native.pattern.is_some() {
        target.pattern = native.pattern.clone();
        target.picture = None;
        target.gradient = None;
        target.color = None;
        if target.fill_choice.is_some() {
            target.fill_choice = None;
        }
    } else if native.gradient.is_some() {
        target.gradient = native.gradient.clone();
        target.picture = None;
        target.pattern = None;
        target.color = None;
        if target.fill_choice.is_some() {
            target.fill_choice = None;
        }
    } else if native.color.is_some() {
        target.color = native.color;
        target.picture = None;
        target.gradient = None;
        target.pattern = None;
        if target.fill_choice.is_some() {
            target.fill_choice =
                Some(if native.color == Some([0, 0, 0, 0]) { gridcraft_model::ChartTextFill::None } else { gridcraft_model::ChartTextFill::Solid });
        }
    }
    target.caps = native.caps.or(target.caps);
    if !native.effects.is_default() {
        target.effects = native.effects.clone();
    }
}

/// The fill slot a text format states: picture over pattern over gradient over solid colour.
enum TextFillSlot<'a> {
    None,
    Picture(&'a gridcraft_model::ChartPictureFill),
    Pattern(&'a gridcraft_model::ChartPattern),
    Gradient(&'a gridcraft_model::ChartGradient),
    Color([u8; 4]),
}

fn text_fill_slot(style: &gridcraft_model::ChartTextFormat) -> TextFillSlot<'_> {
    if let Some(picture) = style.picture.as_ref() {
        TextFillSlot::Picture(picture)
    } else if let Some(pattern) = style.pattern.as_ref() {
        TextFillSlot::Pattern(pattern)
    } else if let Some(gradient) = style.gradient.as_ref() {
        TextFillSlot::Gradient(gradient)
    } else if let Some(color) = style.color {
        TextFillSlot::Color(color)
    } else {
        TextFillSlot::None
    }
}

fn same_text_fill_slot(a: &TextFillSlot<'_>, b: &TextFillSlot<'_>) -> bool {
    match (a, b) {
        (TextFillSlot::None, TextFillSlot::None) => true,
        (TextFillSlot::Picture(a), TextFillSlot::Picture(b)) => a == b,
        (TextFillSlot::Pattern(a), TextFillSlot::Pattern(b)) => a == b,
        (TextFillSlot::Gradient(a), TextFillSlot::Gradient(b)) => a == b,
        (TextFillSlot::Color(a), TextFillSlot::Color(b)) => a == b,
        _ => false,
    }
}

fn set_text_fill_slot(style: &mut gridcraft_model::ChartTextFormat, slot: &TextFillSlot<'_>) {
    style.picture = None;
    style.pattern = None;
    style.gradient = None;
    style.color = None;
    // A stored explicit choice follows the new fill kind: a Solid colour is a local Solid
    // choice, any other fill supersedes it. Without a stored choice the fill stays Automatic.
    if style.fill_choice.is_some() {
        style.fill_choice = match slot {
            TextFillSlot::Color([0, 0, 0, 0]) => Some(gridcraft_model::ChartTextFill::None),
            TextFillSlot::Color(_) => Some(gridcraft_model::ChartTextFill::Solid),
            _ => None,
        };
    }
    match slot {
        TextFillSlot::None => {}
        TextFillSlot::Picture(picture) => style.picture = Some((*picture).clone()),
        TextFillSlot::Pattern(pattern) => style.pattern = Some((*pattern).clone()),
        TextFillSlot::Gradient(gradient) => style.gradient = Some((*gradient).clone()),
        TextFillSlot::Color(color) => style.color = Some(*color),
    }
}

/// Merges a native `c:dLbls` text block into the `data_labels` role and its stored
/// `data_label_options.text` override, property by property. The writer flattens the role and the
/// override into one native block, so an unchanged flattened value must stay in the layer that
/// already holds it (writing it into the role would mask clearing the override, and writing it
/// into the options would mask clearing the role). A native edit lands on the layer that owns the
/// property, so the override still wins at render time; with no override, native styles import
/// into the role.
pub(crate) fn merge_native_data_label_text(
    format: &mut gridcraft_model::ChartFormat,
    native: &gridcraft_model::ChartTextFormat,
    states_effects: bool,
    enabled_block: bool,
) {
    // A disabled `dLbls` is written from the role alone (the options are suppressed natively
    // while the labels are off), so its text belongs to the role. Routing it through the
    // enabled-block ownership merge would overwrite an options-layer size with the role's.
    if !enabled_block {
        let role = format.text.entry("data_labels".to_string()).or_default();
        merge_text_props(role, native);
        if states_effects && native.effects.is_default() {
            role.effects = gridcraft_model::ChartEffects::default();
        }
        return;
    }
    let Some(options) = format.data_label_options.as_mut().filter(|options| options.text != gridcraft_model::ChartTextFormat::default()) else {
        let role = format.text.entry("data_labels".to_string()).or_default();
        merge_text_props(role, native);
        if states_effects && native.effects.is_default() {
            role.effects = gridcraft_model::ChartEffects::default();
        }
        return;
    };
    let role = format.text.entry("data_labels".to_string()).or_default();
    fn apply<T: Clone + PartialEq>(native: &Option<T>, options: &mut Option<T>, role: &mut Option<T>) {
        let Some(value) = native.as_ref() else { return };
        if options.is_some() {
            if options.as_ref() != Some(value) {
                *options = Some(value.clone());
            }
        } else if role.as_ref() != Some(value) {
            *role = Some(value.clone());
        }
    }
    apply(&native.name, &mut options.text.name, &mut role.name);
    apply(&native.size, &mut options.text.size, &mut role.size);
    apply(&native.bold, &mut options.text.bold, &mut role.bold);
    apply(&native.italic, &mut options.text.italic, &mut role.italic);
    apply(&native.caps, &mut options.text.caps, &mut role.caps);
    let native_slot = text_fill_slot(native);
    if !matches!(native_slot, TextFillSlot::None) {
        let owner = if matches!(text_fill_slot(&options.text), TextFillSlot::None) { &mut *role } else { &mut options.text };
        if !same_text_fill_slot(&native_slot, &text_fill_slot(owner)) {
            set_text_fill_slot(owner, &native_slot);
        }
    }
    if !native.effects.is_default() {
        let owner = if options.text.effects.is_default() { &mut *role } else { &mut options.text };
        if owner.effects != native.effects {
            owner.effects = native.effects.clone();
        }
    } else if states_effects {
        let owner = if options.text.effects.is_default() { &mut *role } else { &mut options.text };
        owner.effects = gridcraft_model::ChartEffects::default();
    }
}

/// Whether any text-property layer of a part states an `a:effectLst`, even an empty one.
pub(crate) fn part_states_effects(part: &El) -> bool {
    let txpr = if part.name == "txPr" { Some(part) } else { part.child("txPr") };
    [
        part.path(&["tx", "rich", "p", "r", "rPr"]),
        part.path(&["tx", "rich", "p", "pPr", "defRPr"]),
        txpr.and_then(|t| t.path(&["p", "pPr", "defRPr"])),
    ]
    .into_iter()
    .flatten()
    .any(|rpr| rpr.child("effectLst").is_some())
}

/// Reads the chart's native `c:txPr` text properties into their roles: the chart-wide default,
/// title, legend, data labels, and each primary axis's tick labels and title.
fn merge_native_text(
    format: &mut gridcraft_model::ChartFormat,
    root: &El,
    plot: &El,
    pictures: PictureLookup<'_>,
    primary: &[&str],
    primary_kind: ChartKind,
    theme: &Theme,
) {
    fn merge(format: &mut gridcraft_model::ChartFormat, role: &str, part: Option<&El>, pictures: PictureLookup<'_>, theme: &Theme) {
        let Some(part) = part else { return };
        let native = text_props_from_part_with(part, pictures, theme);
        let states_effects = part_states_effects(part);
        if native == gridcraft_model::ChartTextFormat::default() && !states_effects {
            return;
        }
        // The group `dLbls` `txPr` is the flattened merge of the role and the extension's
        // `data_label_options.text`: route each property to the layer that owns it.
        if role == "data_labels" {
            let deleted = part.child("delete").is_some_and(|e| e.flag("val", true));
            let enabled =
                part.name == "dLbls" && !deleted && (d_lbls_shows(part) || part.child("showLegendKey").is_some_and(|e| e.flag("val", true)));
            merge_native_data_label_text(format, &native, states_effects, enabled);
            return;
        }
        let target = format.text.entry(role.to_string()).or_default();
        merge_text_props(target, &native);
        if states_effects && native.effects.is_default() {
            target.effects = gridcraft_model::ChartEffects::default();
        }
    }
    merge(format, "chart", root.child("txPr"), pictures, theme);
    merge(format, "title", root.path(&["chart", "title"]), pictures, theme);
    merge(format, "legend", root.path(&["chart", "legend"]), pictures, theme);
    let label_block = plot
        .children
        .iter()
        .filter(|g| group_kind(g).is_some())
        .find_map(|g| g.child("dLbls").filter(|dl| d_lbls_shows(dl)))
        .or_else(|| plot.children.iter().filter(|g| group_kind(g).is_some()).find_map(|g| g.child("dLbls")));
    merge(format, "data_labels", label_block, pictures, theme);
    // The category axis is the chart's x role wherever it is drawn (a bar chart puts it on the
    // left); a value axis is x only as a scatter chart's horizontal axis.
    let scatter_axes = matches!(primary_kind, ChartKind::Scatter | ChartKind::ScatterLines | ChartKind::Bubble);
    let role_is_x = |a: &El| {
        if scatter_axes {
            a.name == "valAx" && matches!(a.child_val("axPos"), Some("b" | "t"))
        } else {
            matches!(a.name.as_str(), "catAx" | "dateAx")
        }
    };
    let axes = || {
        plot.children.iter().filter(|a| matches!(a.name.as_str(), "catAx" | "dateAx" | "valAx")).map(|a| {
            let id = a.child_val("axId");
            (a, id.is_some_and(|id| primary.contains(&id)))
        })
    };
    for x in [true, false] {
        let Some((axis, _)) = axes().find(|a| role_is_x(a.0) == x && a.1).or_else(|| axes().find(|a| role_is_x(a.0) == x)) else {
            continue;
        };
        let (tick, title) = if x { ("x_axis", "x_axis_title") } else { ("y_axis", "y_axis_title") };
        merge(format, tick, axis.child("txPr"), pictures, theme);
        merge(format, title, axis.child("title"), pictures, theme);
    }
}

/// A positive DrawingML length attribute in EMU, converted to chart points.
fn emu_attr(e: &El, name: &str) -> Option<f32> {
    e.attr(name).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).map(|v| v / 12700.0)
}

/// A DrawingML angle attribute in 1/60000°, converted to degrees clockwise.
fn angle_attr(e: &El, name: &str) -> Option<f32> {
    e.attr(name).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).map(|v| v / 60000.0)
}

/// An `a:srgbClr` child and its `a:alpha` (1000ths of a percent) as an RGB colour and 0–100 opacity.
fn read_effect_color(e: &El) -> (Option<[u8; 4]>, Option<u8>) {
    let Some(color) = e.child("srgbClr") else { return (None, None) };
    let rgb = color.attr("val").and_then(Color::from_hex).and_then(|color| color.resolve(&Default::default()));
    let alpha =
        color.child_val("alpha").and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).map(|v| (v / 1000.0).round().clamp(0.0, 100.0) as u8);
    (rgb.map(|rgb| [rgb[0], rgb[1], rgb[2], 255]), alpha)
}

fn read_shadow(e: &El) -> ChartShadow {
    let (color, alpha) = read_effect_color(e);
    ChartShadow {
        color,
        alpha,
        blur: emu_attr(e, "blurRad"),
        distance: emu_attr(e, "dist"),
        direction: angle_attr(e, "dir"),
        align: e.attr("algn").filter(|align| matches!(*align, "tl" | "t" | "tr" | "l" | "ctr" | "r" | "bl" | "b" | "br")).map(str::to_string),
        rotate_with_shape: e.attr("rotWithShape").map(|v| matches!(v.trim(), "1" | "true")),
    }
}

fn read_reflection(e: &El) -> ChartReflection {
    let percent = |name: &str| e.attr(name).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).map(|v| v / 1000.0);
    let alpha = |name: &str| percent(name).map(|v| v.clamp(0.0, 100.0).round() as u8);
    ChartReflection {
        blur: emu_attr(e, "blurRad"),
        start_alpha: alpha("stA"),
        end_alpha: alpha("endA"),
        start_pos: percent("stPos"),
        end_pos: percent("endPos"),
        distance: emu_attr(e, "dist"),
        direction: angle_attr(e, "dir"),
        size_x: percent("sx"),
        size_y: percent("sy"),
        rotate_with_shape: e.attr("rotWithShape").map(|v| matches!(v.trim(), "1" | "true")),
    }
}

/// Reads an `a:effectLst` into the model; an absent list means no effects.
pub(crate) fn read_effects(effect_lst: Option<&El>) -> ChartEffects {
    let Some(el) = effect_lst else { return ChartEffects::default() };
    ChartEffects {
        blur: el.child("blur").map(|blur| ChartBlur { radius: emu_attr(blur, "rad").unwrap_or(0.0) }),
        outer_shadow: el.child("outerShdw").map(read_shadow),
        inner_shadow: el.child("innerShdw").map(read_shadow),
        glow: el.child("glow").map(|glow| {
            let (color, alpha) = read_effect_color(glow);
            ChartGlow { color, alpha, radius: emu_attr(glow, "rad") }
        }),
        soft_edge: el.child("softEdge").map(|edge| ChartSoftEdge { radius: emu_attr(edge, "rad").unwrap_or(0.0) }),
        reflection: el.child("reflection").map(read_reflection),
    }
}

/// A picture fill's `a:blipFill`, resolved to the embedded image through the chart part's
/// relationship `r:embed`. Alpha, crop and tiling come from the native fill; an unresolvable
/// relationship reads as absent.
fn read_picture_fill(fill: Option<&El>, pictures: PictureLookup<'_>) -> Option<ChartPictureFill> {
    let fill = fill?;
    let blip = fill.child("blip")?;
    let rid = blip.attr("embed")?;
    let mut picture = pictures?(rid)?;
    if let Some(amt) = blip.child("alphaModFix").and_then(|alpha| alpha.attr("amt")).and_then(|v| v.parse::<f32>().ok()) {
        picture.alpha = Some((amt / 1000.0).round().clamp(0.0, 100.0) as u8);
    }
    let percent = |e: &El, name: &str| e.attr(name).and_then(|v| v.parse::<f32>().ok()).map(|v| v / 1000.0);
    if let Some(src) = fill.child("srcRect") {
        let pct = |name: &str| percent(src, name).unwrap_or(0.0);
        picture.source_rect = Some([pct("l"), pct("t"), pct("r"), pct("b")]);
    }
    picture.tile = fill.child("tile").map(|tile| ChartTile {
        offset_x: percent(tile, "tx"),
        offset_y: percent(tile, "ty"),
        scale_x: percent(tile, "sx"),
        scale_y: percent(tile, "sy"),
        align: tile.attr("algn").map(str::to_string),
        mirror: tile.attr("flip").map(str::to_string).filter(|flip| flip != "none"),
        native_offset_x: tile.attr("tx").and_then(|v| v.parse::<i64>().ok()),
        native_offset_y: tile.attr("ty").and_then(|v| v.parse::<i64>().ok()),
    });
    picture.sanitized()
}

pub(crate) fn read_surface_with(sp: Option<&El>, pictures: PictureLookup<'_>, theme: &Theme) -> gridcraft_model::ChartSurface {
    let mut surface = gridcraft_model::ChartSurface::default();
    if let Some(sp) = sp {
        surface.effects = read_effects(sp.child("effectLst"));
        // One fill slot, in precedence order: a picture, a pattern, a gradient, then a solid fill.
        if let Some(picture) = read_picture_fill(sp.child("blipFill"), pictures) {
            surface.picture = Some(picture);
        } else if let Some(pattern) = sp.child("pattFill").and_then(read_pattern) {
            surface.pattern = Some(pattern);
        } else if let Some(gradient) = sp.child("gradFill").and_then(read_gradient) {
            surface.gradient = Some(gradient);
        } else {
            surface.fill = sp.child("solidFill").and_then(|fill| read_rgba(fill, theme));
        }
        surface.border = sp.path(&["ln", "solidFill"]).and_then(|fill| read_rgba(fill, theme));
        surface.border_width = sp.child("ln").and_then(|l| l.attr("w")).and_then(|v| v.parse::<f32>().ok()).map(|v| v / 12700.0);
        if sp.path(&["ln", "noFill"]).is_some() {
            surface.border_width = Some(0.0);
        }
        if sp.child("noFill").is_some() {
            surface.fill = Some([0, 0, 0, 0]);
            surface.gradient = None;
            surface.pattern = None;
            surface.picture = None;
        }
    }
    surface
}

pub(crate) fn read_surface(sp: Option<&El>, theme: &Theme) -> gridcraft_model::ChartSurface {
    read_surface_with(sp, None, theme)
}

/// Merges explicitly present native shape properties over a chart-format extension.
pub(crate) fn merge_native_surface(target: &mut gridcraft_model::ChartSurface, sp: Option<&El>, theme: &Theme) {
    merge_native_surface_with(target, sp, None, theme);
}

pub(crate) fn merge_native_surface_with(target: &mut gridcraft_model::ChartSurface, sp: Option<&El>, pictures: PictureLookup<'_>, theme: &Theme) {
    let Some(sp) = sp else { return };
    let native = read_surface_with(Some(sp), pictures, theme);
    // A native fill element (solid, gradient, pattern, picture, or `noFill`) replaces the stored
    // fill; otherwise the extension remains the fallback for a property DrawingML did not state.
    if sp.child("solidFill").is_some()
        || sp.child("noFill").is_some()
        || sp.child("gradFill").is_some()
        || sp.child("pattFill").is_some()
        || sp.child("blipFill").is_some()
    {
        target.fill = native.fill;
        target.gradient = native.gradient.clone();
        target.pattern = native.pattern.clone();
        target.picture = native.picture.clone();
    }
    if sp.child("effectLst").is_some() {
        target.effects = native.effects.clone();
    }
    if let Some(ln) = sp.child("ln") {
        // A native solid colour replaces the stored border; `noFill` only hides the width, so
        // the stored colour survives for showing the border again.
        if ln.child("solidFill").is_some() {
            target.border = native.border;
        }
        if ln.attr("w").is_some() || ln.child("noFill").is_some() {
            target.border_width = native.border_width;
        }
    }
}

fn rgba_xml(c: [u8; 4]) -> String {
    format!("<a:srgbClr val=\"{:02X}{:02X}{:02X}\"><a:alpha val=\"{}\"/></a:srgbClr>", c[0], c[1], c[2], (c[3] as u32 * 100000 + 127) / 255)
}

/// A non-negative finite length in points as DrawingML EMUs.
fn emu_xml(value: Option<f32>) -> Option<i64> {
    value.filter(|value| value.is_finite() && *value >= 0.0).map(|value| (f64::from(value) * 12700.0).round() as i64)
}

/// A finite direction in degrees as DrawingML's 1/60000°.
fn angle_xml(value: Option<f32>) -> Option<i64> {
    value.filter(|value| value.is_finite()).map(|value| (f64::from(value.rem_euclid(360.0)) * 60000.0).round() as i64)
}

/// A non-negative finite percentage as DrawingML's 1000ths of a percent.
fn percent_xml(value: Option<f32>) -> Option<i64> {
    value.filter(|value| value.is_finite() && *value >= 0.0).map(|value| (f64::from(value) * 1000.0).round() as i64)
}

fn effect_align(align: Option<&str>) -> Option<&str> {
    align.filter(|align| matches!(*align, "tl" | "t" | "tr" | "l" | "ctr" | "r" | "bl" | "b" | "br"))
}

/// The automatic colours the renderer's effects fall back to; a DrawingML `a:glow`/shadow element
/// needs a colour child even when the model stores none.
const DEFAULT_GLOW_COLOR: [u8; 4] = [89, 89, 89, 255];
const DEFAULT_SHADOW_COLOR: [u8; 4] = [0, 0, 0, 255];

/// An effect colour with its 0–100 opacity; a colour's own alpha is used when none is set.
fn effect_color_xml(color: Option<[u8; 4]>, alpha: Option<u8>) -> String {
    let Some(color) = color else { return String::new() };
    let alpha = alpha.or_else(|| (color[3] != 255).then_some(((u16::from(color[3]) * 100 + 127) / 255) as u8));
    let rgb = format!("<a:srgbClr val=\"{:02X}{:02X}{:02X}\"", color[0], color[1], color[2]);
    match alpha {
        Some(alpha) => format!("{rgb}><a:alpha val=\"{}\"/></a:srgbClr>", u32::from(alpha.min(100)) * 1000),
        None => format!("{rgb}/>"),
    }
}

fn shadow_xml(tag: &str, shadow: &ChartShadow, outer: bool) -> String {
    let mut attrs = String::new();
    if let Some(blur) = emu_xml(shadow.blur) {
        let _ = write!(attrs, " blurRad=\"{blur}\"");
    }
    if let Some(dist) = emu_xml(shadow.distance) {
        let _ = write!(attrs, " dist=\"{dist}\"");
    }
    if let Some(dir) = angle_xml(shadow.direction) {
        let _ = write!(attrs, " dir=\"{dir}\"");
    }
    if outer {
        if let Some(align) = effect_align(shadow.align.as_deref()) {
            let _ = write!(attrs, " algn=\"{align}\"");
        }
        if let Some(rotate) = shadow.rotate_with_shape {
            let _ = write!(attrs, " rotWithShape=\"{}\"", u8::from(rotate));
        }
    }
    // DrawingML requires a colour child; an automatic shadow keeps the renderer's default.
    let color = effect_color_xml(Some(shadow.color.unwrap_or(DEFAULT_SHADOW_COLOR)), shadow.alpha);
    format!("<a:{tag}{attrs}>{color}</a:{tag}>")
}

fn reflection_xml(reflection: &ChartReflection) -> String {
    let mut attrs = String::new();
    for (name, value) in [
        ("blurRad", emu_xml(reflection.blur)),
        ("stA", percent_xml(reflection.start_alpha.map(f32::from))),
        ("stPos", percent_xml(reflection.start_pos)),
    ] {
        if let Some(value) = value {
            let _ = write!(attrs, " {name}=\"{value}\"");
        }
    }
    for (name, value) in [
        ("endA", percent_xml(reflection.end_alpha.map(f32::from))),
        ("endPos", percent_xml(reflection.end_pos)),
        ("dist", emu_xml(reflection.distance)),
        ("dir", angle_xml(reflection.direction)),
        ("sx", percent_xml(reflection.size_x)),
        ("sy", percent_xml(reflection.size_y)),
    ] {
        if let Some(value) = value {
            let _ = write!(attrs, " {name}=\"{value}\"");
        }
    }
    if let Some(rotate) = reflection.rotate_with_shape {
        let _ = write!(attrs, " rotWithShape=\"{}\"", u8::from(rotate));
    }
    format!("<a:reflection{attrs}/>")
}

/// An `a:effectLst` in schema order (blur, glow, inner and outer shadow, reflection, soft edge),
/// or empty when no effect is set.
fn effects_xml(effects: &ChartEffects) -> String {
    if effects.is_default() {
        return String::new();
    }
    let mut s = String::from("<a:effectLst>");
    if let Some(blur) = &effects.blur
        && let Some(rad) = emu_xml(Some(blur.radius))
    {
        let _ = write!(s, "<a:blur rad=\"{rad}\"/>");
    }
    if let Some(glow) = &effects.glow {
        let rad = emu_xml(glow.radius).map(|rad| format!(" rad=\"{rad}\"")).unwrap_or_default();
        // DrawingML requires a colour child; an automatic glow keeps the renderer's default.
        let color = effect_color_xml(Some(glow.color.unwrap_or(DEFAULT_GLOW_COLOR)), glow.alpha);
        let _ = write!(s, "<a:glow{rad}>{color}</a:glow>");
    }
    if let Some(shadow) = &effects.inner_shadow {
        s.push_str(&shadow_xml("innerShdw", shadow, false));
    }
    if let Some(shadow) = &effects.outer_shadow {
        s.push_str(&shadow_xml("outerShdw", shadow, true));
    }
    if let Some(reflection) = &effects.reflection {
        s.push_str(&reflection_xml(reflection));
    }
    if let Some(edge) = &effects.soft_edge
        && let Some(rad) = emu_xml(Some(edge.radius))
    {
        let _ = write!(s, "<a:softEdge rad=\"{rad}\"/>");
    }
    s.push_str("</a:effectLst>");
    s
}

/// An `a:gradFill` for a sanitized gradient: stops in permille (written as 1000ths of a percent)
/// and either a linear angle (in 1/60000°) or a path shape. An empty string when the gradient
/// cannot render.
fn gradient_xml(gradient: &ChartGradient) -> String {
    let Some(gradient) = gradient.sanitized() else { return String::new() };
    let mut s = String::from("<a:gradFill><a:gsLst>");
    for stop in &gradient.stops {
        // `a:alpha` is a multiplier on the colour's own alpha; both can be set at once. An
        // explicit stop alpha is kept even at 100 so the model's `Some(100)` round-trips; an
        // opaque stop with no explicit alpha omits the element.
        let opacity = f32::from(stop.alpha.unwrap_or(100).min(100)) * f32::from(stop.color[3]) / 255.0;
        let alpha = (stop.alpha.is_some() || stop.color[3] != 255).then_some(opacity.round() as u8);
        let _ = write!(
            s,
            "<a:gs pos=\"{}\"><a:srgbClr val=\"{:02X}{:02X}{:02X}\"",
            u32::from(stop.pos) * 100,
            stop.color[0],
            stop.color[1],
            stop.color[2]
        );
        if let Some(alpha) = alpha {
            let _ = write!(s, "><a:alpha val=\"{}\"/></a:srgbClr>", u32::from(alpha) * 1000);
        } else {
            s.push_str("/>");
        }
        s.push_str("</a:gs>");
    }
    s.push_str("</a:gsLst>");
    match (gradient.angle, gradient.path) {
        (Some(angle), _) => {
            let _ = write!(s, "<a:lin ang=\"{}\"/>", (angle * 60000.0).round() as i64);
        }
        (None, Some(ChartGradientPath::Circle)) => s.push_str("<a:path path=\"circle\"/>"),
        (None, Some(ChartGradientPath::Rect)) => s.push_str("<a:path path=\"rect\"/>"),
        (None, Some(ChartGradientPath::Shape)) => s.push_str("<a:path path=\"shape\"/>"),
        (None, Some(ChartGradientPath::Linear) | None) => s.push_str("<a:lin ang=\"0\"/>"),
    }
    s.push_str("</a:gradFill>");
    s
}

/// An `a:pattFill` for a known preset, with the foreground and background colours; `None` when
/// the preset cannot render.
fn pattern_xml(pattern: &ChartPattern) -> Option<String> {
    let pattern = pattern.clone().sanitized()?;
    Some(format!(
        r#"<a:pattFill prst="{}"><a:fgClr>{}</a:fgClr><a:bgClr>{}</a:bgClr></a:pattFill>"#,
        pattern.preset,
        rgba_xml(pattern.foreground),
        rgba_xml(pattern.background)
    ))
}

/// Allocates media parts and chart-part relationships for picture fills.
pub(crate) trait PictureSink {
    /// Writes the picture's media part (when needed) and returns the relationship id that
    /// `a:blip@r:embed` references; `None` writes no picture fill at all.
    fn embed(&mut self, picture: &ChartPictureFill) -> Option<String>;
    /// The formatting location the picture was written for, so an extension fallback can tell
    /// which element actually owns the native relationship.
    fn embed_at(&mut self, _location: &str, picture: &ChartPictureFill) -> Option<String> {
        self.embed(picture)
    }
}
/// The sink for XML written outside a package (chartex): no media, no relationships.
pub(crate) struct NoPicture;

impl PictureSink for NoPicture {
    fn embed(&mut self, _picture: &ChartPictureFill) -> Option<String> {
        None
    }
}

/// The sink for chart XML written without its package (tests): relationship ids are numbered so
/// the native fill is visible, but no media parts are written.
#[cfg(test)]
pub(crate) struct PictureRids {
    next: u32,
}

#[cfg(test)]
impl PictureRids {
    pub(crate) const fn new() -> Self {
        Self { next: 0 }
    }
}

#[cfg(test)]
impl PictureSink for PictureRids {
    fn embed(&mut self, _picture: &ChartPictureFill) -> Option<String> {
        self.next += 1;
        Some(format!("rId{}", self.next))
    }
}

/// The sink for a classic chart part: `xl/charts/_rels/chartN.xml.rels` relationships to
/// `xl/media/imageN.ext` parts. A chart part owns its media file: the same bytes embedded by two
/// charts become two media parts, while repeated fills of one chart share a relationship.
pub(crate) struct ChartMedia<'a> {
    out: &'a mut crate::write::Out,
    rels: &'a mut crate::write::Rels,
    written: HashMap<(String, [u8; 32]), String>,
}

impl<'a> ChartMedia<'a> {
    pub(crate) fn new(out: &'a mut crate::write::Out, rels: &'a mut crate::write::Rels) -> Self {
        Self { out, rels, written: HashMap::new() }
    }
}

impl PictureSink for ChartMedia<'_> {
    fn embed(&mut self, picture: &ChartPictureFill) -> Option<String> {
        let ext = crate::drawing::image_ext(&picture.mime, &picture.data);
        let key = (ext.to_string(), sha2::Sha256::digest(&*picture.data).into());
        if let Some(rid) = self.written.get(&key) {
            return Some(rid.clone());
        }
        self.out.default_type(ext, crate::drawing::image_content_type(ext));
        let file = self.out.unique_image_part(ext, &picture.data);
        let rid = self.rels.add("image", &format!("../media/{file}"));
        self.written.insert(key, rid.clone());
        Some(rid)
    }
}
/// Remembers which picture payloads the native XML gained a relationship for, so fills whose
/// element was omitted can be kept in the extension as a fallback.
struct TrackingSink<'a> {
    inner: &'a mut dyn PictureSink,
    written: std::collections::HashSet<(String, [u8; 32])>,
}

impl PictureSink for TrackingSink<'_> {
    fn embed(&mut self, picture: &ChartPictureFill) -> Option<String> {
        self.embed_at("", picture)
    }

    fn embed_at(&mut self, location: &str, picture: &ChartPictureFill) -> Option<String> {
        let rid = self.inner.embed(picture);
        if rid.is_some() {
            self.written.insert((location.to_string(), sha2::Sha256::digest(&*picture.data).into()));
        }
        rid
    }
}

/// A percentage in DrawingML's 1000ths of a percent.
fn percent_attr(value: f32) -> i64 {
    (f64::from(value) * 1000.0).round() as i64
}

/// An `a:blipFill` referencing `rid`: stretched unless tiled, with alpha and crop when set.
fn blip_fill_xml(picture: &ChartPictureFill, rid: &str) -> String {
    let mut s = String::from("<a:blipFill>");
    let alpha = picture.alpha.filter(|alpha| *alpha < 100);
    match alpha {
        Some(alpha) => {
            let _ = write!(s, "<a:blip r:embed=\"{rid}\"><a:alphaModFix amt=\"{}\"/></a:blip>", u32::from(alpha) * 1000);
        }
        None => {
            let _ = write!(s, "<a:blip r:embed=\"{rid}\"/>");
        }
    }
    if let Some([left, top, right, bottom]) = picture.source_rect {
        let _ = write!(
            s,
            "<a:srcRect l=\"{}\" t=\"{}\" r=\"{}\" b=\"{}\"/>",
            percent_attr(left),
            percent_attr(top),
            percent_attr(right),
            percent_attr(bottom)
        );
    }
    match &picture.tile {
        Some(tile) => {
            s.push_str("<a:tile");
            if let Some(value) = tile.native_offset_x {
                let _ = write!(s, " tx=\"{value}\"");
            } else if let Some(value) = tile.offset_x {
                let _ = write!(s, " tx=\"{}\"", percent_attr(value));
            }
            if let Some(value) = tile.native_offset_y {
                let _ = write!(s, " ty=\"{value}\"");
            } else if let Some(value) = tile.offset_y {
                let _ = write!(s, " ty=\"{}\"", percent_attr(value));
            }
            if let Some(value) = tile.scale_x {
                let _ = write!(s, " sx=\"{}\"", percent_attr(value));
            }
            if let Some(value) = tile.scale_y {
                let _ = write!(s, " sy=\"{}\"", percent_attr(value));
            }
            if let Some(align) = tile.align.as_deref().filter(|align| matches!(*align, "tl" | "t" | "tr" | "l" | "ctr" | "r" | "bl" | "b" | "br")) {
                let _ = write!(s, " algn=\"{align}\"");
            }
            if let Some(flip) = tile.mirror.as_deref().filter(|flip| matches!(*flip, "x" | "y" | "xy")) {
                let _ = write!(s, " flip=\"{flip}\"");
            }
            s.push_str("/>");
        }
        None => s.push_str("<a:stretch><a:fillRect/></a:stretch>"),
    }
    s.push_str("</a:blipFill>");
    s
}

pub(crate) fn surface_xml(style: &gridcraft_model::ChartSurface, prefix: &str) -> String {
    surface_xml_with(style, prefix, &mut NoPicture)
}

pub(crate) fn surface_xml_with(style: &gridcraft_model::ChartSurface, prefix: &str, sink: &mut dyn PictureSink) -> String {
    surface_xml_at(style, prefix, "", sink)
}

pub(crate) fn surface_xml_at(style: &gridcraft_model::ChartSurface, prefix: &str, location: &str, sink: &mut dyn PictureSink) -> String {
    if *style == Default::default() {
        return String::new();
    }
    let mut s = format!("<{prefix}:spPr>");
    if let Some(picture) = style.picture.clone().and_then(|picture| picture.sanitized())
        && let Some(rid) = sink.embed_at(location, &picture)
    {
        s.push_str(&blip_fill_xml(&picture, &rid));
    } else if let Some(pattern) = style.pattern.as_ref().and_then(pattern_xml) {
        s.push_str(&pattern);
    } else if let Some(gradient) = style.gradient.as_ref().and_then(|gradient| gradient.sanitized()) {
        s.push_str(&gradient_xml(&gradient));
    } else if let Some(fill) = style.fill {
        let _ = write!(s, "<a:solidFill>{}</a:solidFill>", rgba_xml(fill));
    }
    if style.border.is_some() || style.border_width.is_some() {
        let w = style.border_width.unwrap_or(1.0);
        let _ = write!(s, "<a:ln w=\"{}\">", (w * 12700.0).round() as u32);
        if w == 0.0 {
            s.push_str("<a:noFill/>");
        } else {
            let _ = write!(s, "<a:solidFill>{}</a:solidFill>", rgba_xml(style.border.unwrap_or([217, 217, 217, 255])));
        }
        s.push_str("</a:ln>");
    }
    s.push_str(&effects_xml(&style.effects));
    let _ = write!(s, "</{prefix}:spPr>");
    s
}

fn sanitize_width(width: &mut Option<f32>) {
    *width = width.filter(|value| value.is_finite() && (0.0..=20.0).contains(value));
}

fn sanitize_axis_values(axis: &mut gridcraft_model::ChartAxis) {
    let bound_ok = |value: f64| value.is_finite() && value.abs() <= 1e100 && (!axis.logarithmic || value > 0.0);
    axis.minimum = axis.minimum.filter(|value| bound_ok(*value));
    axis.maximum = axis.maximum.filter(|value| bound_ok(*value));
    if axis.minimum.zip(axis.maximum).is_some_and(|(minimum, maximum)| maximum <= minimum) {
        axis.minimum = None;
        axis.maximum = None;
    }
    axis.major_unit = axis.major_unit.filter(|value| value.is_finite() && *value > 0.0 && *value <= 1e100);
    axis.minor_unit = axis.minor_unit.filter(|value| value.is_finite() && *value > 0.0 && *value <= 1e100);
    axis.display_unit = axis.display_unit.filter(|value| value.is_finite() && *value > 0.0 && *value <= 1e100);
    if axis.display_unit.is_none() {
        axis.display_unit_label = false;
    }
    axis.number_format = axis.number_format.take().filter(|value| value.len() <= 256);
    axis.major_tick = axis.major_tick.take().filter(|value| matches!(value.as_str(), "none" | "in" | "out" | "cross"));
    axis.minor_tick = axis.minor_tick.take().filter(|value| matches!(value.as_str(), "none" | "in" | "out" | "cross"));
    sanitize_width(&mut axis.line.width);
    sanitize_width(&mut axis.tick_line.width);
}

fn sanitize_shadow(mut shadow: ChartShadow) -> Option<ChartShadow> {
    let length = |value: Option<f32>| value.filter(|value| value.is_finite() && *value >= 0.0);
    shadow.alpha = shadow.alpha.map(|alpha| alpha.min(100));
    shadow.blur = length(shadow.blur);
    shadow.distance = length(shadow.distance);
    shadow.direction = shadow.direction.filter(|value| value.is_finite()).map(|value| value.rem_euclid(360.0));
    shadow.align = effect_align(shadow.align.as_deref()).map(str::to_string);
    (shadow != ChartShadow::default()).then_some(shadow)
}

/// Drops effect values DrawingML cannot express (negative or non-finite lengths, out-of-range
/// opacity, unknown shadow alignment) and normalizes directions to 0–360°.
fn sanitize_effects(effects: &mut ChartEffects) {
    let length = |value: Option<f32>| value.filter(|value| value.is_finite() && *value >= 0.0);
    effects.blur = effects.blur.take().filter(|blur| blur.radius.is_finite() && blur.radius >= 0.0);
    effects.outer_shadow = effects.outer_shadow.take().and_then(sanitize_shadow);
    effects.inner_shadow = effects.inner_shadow.take().and_then(sanitize_shadow);
    effects.glow = effects.glow.take().and_then(|mut glow| {
        glow.alpha = glow.alpha.map(|alpha| alpha.min(100));
        if glow.color.is_none() {
            glow.alpha = None;
        }
        glow.radius = length(glow.radius);
        (glow != ChartGlow::default()).then_some(glow)
    });
    effects.soft_edge = effects.soft_edge.take().filter(|edge| edge.radius.is_finite() && edge.radius >= 0.0);
    effects.reflection = effects.reflection.take().and_then(|mut reflection| {
        reflection.start_alpha = reflection.start_alpha.map(|alpha| alpha.min(100));
        reflection.end_alpha = reflection.end_alpha.map(|alpha| alpha.min(100));
        reflection.blur = length(reflection.blur);
        let percent = |value: Option<f32>| value.filter(|value| value.is_finite()).map(|value| value.clamp(0.0, 100.0));
        reflection.start_pos = percent(reflection.start_pos);
        reflection.end_pos = percent(reflection.end_pos);
        reflection.distance = length(reflection.distance);
        reflection.direction = reflection.direction.filter(|value| value.is_finite()).map(|value| value.rem_euclid(360.0));
        reflection.size_x = percent(reflection.size_x);
        reflection.size_y = percent(reflection.size_y);
        (reflection != ChartReflection::default()).then_some(reflection)
    });
}

/// Normalizes imported formatting to the bounds accepted by chart editing commands.
/// Call after native properties have been merged over an optional GridCraft extension.
pub(crate) fn sanitize_chart_format(format: &mut gridcraft_model::ChartFormat) {
    sanitize_axis_values(&mut format.x_axis);
    sanitize_axis_values(&mut format.y_axis);
    let position_ok = |position: [f32; 2]| position.iter().all(|value| value.is_finite() && (0.0..=1.0).contains(value));
    format.legend_position = format.legend_position.filter(|position| position_ok(*position));
    format.trendline_label_position = format.trendline_label_position.filter(|position| position_ok(*position));
    sanitize_width(&mut format.horizontal_gridline.width);
    sanitize_width(&mut format.vertical_gridline.width);
    sanitize_width(&mut format.border_width);
    sanitize_width(&mut format.chart_area.border_width);
    sanitize_width(&mut format.plot_area.border_width);
    sanitize_width(&mut format.legend.border_width);
    format.legend.gradient = format.legend.gradient.take().and_then(|gradient| gradient.sanitized());
    format.legend.pattern = format.legend.pattern.take().and_then(|pattern| pattern.sanitized());
    format.legend.picture = format.legend.picture.take().and_then(|picture| picture.sanitized());
    sanitize_effects(&mut format.legend.effects);
    if let Some(mut options) = format.data_label_options.take() {
        options.position = options.position.take().and_then(|position| label_position_to_model(&position).map(str::to_string));
        options.number_format = options.number_format.take().filter(|format| !format.is_empty() && format.len() <= 256);
        if options.number_format_linked {
            options.number_format = None;
        }
        sanitize_width(&mut options.fill.border_width);
        for point in options.points.values_mut() {
            sanitize_width(&mut point.fill.border_width);
        }
        sanitize_text_format(&mut options.text);
        for point in options.points.values_mut() {
            sanitize_text_format(&mut point.text);
        }
        options.fill.gradient = options.fill.gradient.take().and_then(|gradient| gradient.sanitized());
        options.fill.pattern = options.fill.pattern.take().and_then(|pattern| pattern.sanitized());
        options.fill.picture = options.fill.picture.take().and_then(|picture| picture.sanitized());
        sanitize_effects(&mut options.fill.effects);
        options.text.gradient = options.text.gradient.take().and_then(|gradient| gradient.sanitized());
        options.text.pattern = options.text.pattern.take().and_then(|pattern| pattern.sanitized());
        options.text.picture = options.text.picture.take().and_then(|picture| picture.sanitized());
        sanitize_effects(&mut options.text.effects);
        format.data_label_options = (!options.is_default()).then_some(options);
    }
    for surface in [&mut format.chart_area, &mut format.plot_area] {
        surface.gradient = surface.gradient.take().and_then(|gradient| gradient.sanitized());
        surface.pattern = surface.pattern.take().and_then(|pattern| pattern.sanitized());
        surface.picture = surface.picture.take().and_then(|picture| picture.sanitized());
        sanitize_effects(&mut surface.effects);
    }
    format.gap_width = format.gap_width.filter(|value| value.is_finite() && (0.0..=500.0).contains(value));
    format.overlap = format.overlap.filter(|value| value.is_finite() && (-100.0..=100.0).contains(value));

    format.series.retain(|index, _| *index < 256);
    for style in format.series.values_mut() {
        sanitize_width(&mut style.line_width);
        sanitize_width(&mut style.border_width);
        sanitize_width(&mut style.marker_border_width);
        style.gradient = style.gradient.take().and_then(|gradient| gradient.sanitized());
        style.pattern = style.pattern.take().and_then(|pattern| pattern.sanitized());
        style.picture = style.picture.take().and_then(|picture| picture.sanitized());
        sanitize_effects(&mut style.effects);
        if let Some(labels) = style.data_labels.as_mut() {
            sanitize_width(&mut labels.fill.border_width);
            sanitize_text_format(&mut labels.text);
            for point in labels.points.values_mut() {
                sanitize_width(&mut point.fill.border_width);
                sanitize_text_format(&mut point.text);
            }
        }
        style.marker_size = style.marker_size.filter(|value| value.is_finite() && (2.0..=72.0).contains(value));
        style.marker = style
            .marker
            .take()
            .filter(|marker| matches!(marker.as_str(), "none" | "circle" | "square" | "diamond" | "triangle" | "cross" | "plus" | "star" | "dash"));
        let mut kept = 0;
        style.points.retain(|_, point| {
            sanitize_width(&mut point.line_width);
            point.marker_size = point.marker_size.filter(|value| value.is_finite() && (2.0..=72.0).contains(value));
            point.marker = point.marker.take().filter(|marker| POINT_MARKERS.contains(&marker.as_str()));
            if *point == gridcraft_model::ChartPointFormat::default() {
                return false;
            }
            kept += 1;
            kept <= MAX_POINT_FORMATS
        });
    }
    format.series.retain(|_, style| *style != gridcraft_model::ChartSeriesFormat::default());

    format.text.retain(|role, style| {
        if !matches!(
            role.as_str(),
            "chart" | "title" | "legend" | "x_axis" | "y_axis" | "x_axis_title" | "y_axis_title" | "data_labels" | "trendline"
        ) {
            return false;
        }
        style.size = style.size.filter(|value| value.is_finite() && (1.0..=144.0).contains(value));
        style.gradient = style.gradient.take().and_then(|gradient| gradient.sanitized());
        style.pattern = style.pattern.take().and_then(|pattern| pattern.sanitized());
        style.picture = style.picture.take().and_then(|picture| picture.sanitized());
        sanitize_effects(&mut style.effects);
        style.name = style.name.take().filter(|name| name.len() <= 256);
        style.name.is_some()
            || style.size.is_some()
            || style.color.is_some()
            || style.gradient.is_some()
            || style.pattern.is_some()
            || style.picture.is_some()
            || !style.effects.is_default()
            || style.bold.is_some()
            || style.italic.is_some()
            || style.caps.is_some()
            || style.fill_choice.is_some()
    });
}

/// Clamps a nested text format to the validator's limits (1..=144 pt, font names up to 256
/// bytes), so an imported label block never carries values `chart.set` would reject.
fn sanitize_text_format(text: &mut gridcraft_model::ChartTextFormat) {
    text.size = text.size.filter(|size| size.is_finite()).map(|size| size.clamp(1.0, 144.0));
    text.name = text.name.take().filter(|name| name.len() <= 256);
}

/// Visits every picture slot the native writer can omit from a classic chart part, keyed by the
/// location name the extension media sidecar and `clear_pictures` use.
fn for_each_extension_picture(format: &mut gridcraft_model::ChartFormat, mut visit: impl FnMut(&str, &mut Option<ChartPictureFill>)) {
    visit("chart_area", &mut format.chart_area.picture);
    visit("plot_area", &mut format.plot_area.picture);
    visit("legend", &mut format.legend.picture);
    if let Some(options) = &mut format.data_label_options {
        visit("data_label_fill", &mut options.fill.picture);
        visit("data_label_text", &mut options.text.picture);
    }
    for (role, style) in format.text.iter_mut() {
        visit(&format!("text:{role}"), &mut style.picture);
    }
    for (index, style) in format.series.iter_mut() {
        visit(&format!("series:{index}"), &mut style.picture);
    }
}

/// The mutable picture slot an extension media reference names.
fn extension_picture_mut<'a>(format: &'a mut gridcraft_model::ChartFormat, location: &str) -> Option<&'a mut ChartPictureFill> {
    match location {
        "chart_area" => format.chart_area.picture.as_mut(),
        "plot_area" => format.plot_area.picture.as_mut(),
        "legend" => format.legend.picture.as_mut(),
        "data_label_fill" => format.data_label_options.as_mut()?.fill.picture.as_mut(),
        "data_label_text" => format.data_label_options.as_mut()?.text.picture.as_mut(),
        _ => {
            if let Some(role) = location.strip_prefix("text:") {
                format.text.get_mut(role)?.picture.as_mut()
            } else if let Some(index) = location.strip_prefix("series:") {
                format.series.get_mut(&index.parse::<usize>().ok()?)?.picture.as_mut()
            } else {
                None
            }
        }
    }
}

/// `written` is the set of picture payloads a native relationship was emitted for. Fills absent
/// from it (a hidden legend, an undrawn element) stay in the extension as a fallback; `None`
/// means no native output exists and every picture is stripped.
fn clear_pictures(format: &mut gridcraft_model::ChartFormat, written: Option<&std::collections::HashSet<(String, [u8; 32])>>) {
    for_each_extension_picture(format, |location, picture| {
        if picture.as_ref().is_some_and(|picture| {
            written.is_none()
                || written.is_some_and(|written| {
                    let hash: [u8; 32] = sha2::Sha256::digest(&*picture.data).into();
                    written.contains(&(location.to_string(), hash))
                })
        }) {
            *picture = None;
        }
    });
}

/// Most decoded bytes an inline picture payload in a chart extension may carry. Classic charts
/// keep pictures in media parts (the sidecar carries them), but ChartEx has no picture
/// relationship and writes them inline in the extension JSON, so the reader accepts a bounded
/// inline payload; the bound keeps the extra decoded buffer small next to the part/package
/// limits, which only bound the encoded text. `base64` expands 4/3.
const MAX_INLINE_PICTURE_BYTES: usize = gridcraft_model::MAX_CHART_PICTURE_BYTES;

/// Ledger of one JSON string value's length (0 for non-strings), without allocating the value.
struct JsonStringLen(usize);
impl<'de> serde::Deserialize<'de> for JsonStringLen {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = JsonStringLen;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(JsonStringLen(base64_decoded_len(v)))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(JsonStringLen(base64_decoded_len(&v)))
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(JsonStringLen(0))
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(JsonStringLen(0))
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(JsonStringLen(0))
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(JsonStringLen(0))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(JsonStringLen(0))
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(JsonStringLen(0))
            }
            fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
                <JsonStringLen as serde::Deserialize>::deserialize(d)
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// An object key, compared after JSON unescaping.
struct JsonKey(bool);
impl<'de> serde::Deserialize<'de> for JsonKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = JsonKey;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object key")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(JsonKey(v == "data"))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(JsonKey(v == "data"))
            }
        }
        deserializer.deserialize_string(V)
    }
}

/// Sum of the lengths of every string value under a `data` key (decoded key), without decoding
/// base64 payloads or building a value tree.
struct InlineDataScan(usize);
impl<'de> serde::Deserialize<'de> for InlineDataScan {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = InlineDataScan;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("chart extension JSON")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut total = 0usize;
                while let Some(key) = map.next_key::<JsonKey>()? {
                    if key.0 {
                        total = total.saturating_add(map.next_value::<JsonStringLen>()?.0);
                    } else {
                        total = total.saturating_add(map.next_value::<InlineDataScan>()?.0);
                    }
                }
                Ok(InlineDataScan(total))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut total = 0usize;
                while let Some(item) = seq.next_element::<InlineDataScan>()? {
                    total = total.saturating_add(item.0);
                }
                Ok(InlineDataScan(total))
            }
            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(InlineDataScan(0))
            }
            fn visit_string<E: serde::de::Error>(self, _: String) -> Result<Self::Value, E> {
                Ok(InlineDataScan(0))
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(InlineDataScan(0))
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(InlineDataScan(0))
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(InlineDataScan(0))
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(InlineDataScan(0))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(InlineDataScan(0))
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(InlineDataScan(0))
            }
            fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
                <InlineDataScan as serde::Deserialize>::deserialize(d)
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// Decoded bytes a base64 string value stands for, counted with the model decoder's rules:
/// whitespace and padding are ignored, and every four alphabet characters yield three bytes
/// (unpadded input of 2 or 3 characters yields 1 or 2 bytes).
fn base64_decoded_len(s: &str) -> usize {
    let chars = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').count();
    chars * 3 / 4
}

/// Decoded picture bytes of every `data` string value in the extension JSON, using serde's decoded
/// keys so an escaped key (`"d\u0061ta"`) cannot hide a payload, and accounting for base64 padding
/// so `"QQ=="` counts as one byte, not three.
fn inline_picture_data_len(json: &str) -> Option<usize> {
    serde_json::from_str::<InlineDataScan>(json).ok().map(|scan| scan.0)
}

/// Whether the extension's inline picture payload decodes within `limit` bytes.
fn inline_picture_within(json: &str, limit: usize) -> bool {
    inline_picture_data_len(json).is_some_and(|len| len <= limit)
}

pub(crate) fn read_custom_format(root: &El, pictures: PictureLookup<'_>) -> Option<gridcraft_model::ChartFormat> {
    let ext = root.child("extLst")?.kids("ext").find(|e| e.attr("uri") == Some("{CE01AC23-6FC7-453A-BE98-475249444346}"))?;
    let text = &ext.child("format")?.text;
    // ChartEx keeps its pictures inline in the JSON (no picture relationship path); classic
    // charts use media parts. Serde would decode an inline base64 `data` value straight into
    // the chart model with no media-specific limit, before any sanitization or native
    // precedence, so bound the decoded payload before parsing (falling back to the native parse
    // when it is over the bound) instead of allocating it.
    if !inline_picture_within(text, MAX_INLINE_PICTURE_BYTES) {
        return None;
    }
    let mut format: gridcraft_model::ChartFormat = serde_json::from_str(text).ok()?;
    // Extension-only pictures travel as package media references beside the JSON (never
    // base64-inlined): attach their bytes through the chart part's relationship lookup.
    for media in ext.kids("media") {
        let (Some(location), Some(rid)) = (media.attr("loc"), media.attr("embed")) else { continue };
        let Some(resolved) = pictures.and_then(|lookup| lookup(rid)) else { continue };
        let Some(fill) = extension_picture_mut(&mut format, location) else { continue };
        if fill.data.is_empty() {
            fill.data = resolved.data;
            fill.mime = resolved.mime;
        }
    }
    sanitize_chart_format(&mut format);
    Some(format)
}

/// The GridCraft extension for `format`, without picture fills: their bytes live in media parts
/// referenced from the native XML, never base64-inlined in the chart part.
#[cfg(test)]
pub(crate) fn format_extension(format: &gridcraft_model::ChartFormat, prefix: &str) -> String {
    let mut stored = format.clone();
    clear_pictures(&mut stored, None);
    extension_xml(&stored, prefix)
}

/// As [`format_extension`], but keeps pictures whose native output was omitted as an extension
/// fallback, so a hidden element's fill survives a save/reopen cycle.
pub(crate) fn format_extension_native(
    format: &gridcraft_model::ChartFormat,
    prefix: &str,
    written: &std::collections::HashSet<(String, [u8; 32])>,
) -> String {
    let mut stored = format.clone();
    clear_pictures(&mut stored, Some(written));
    extension_xml(&stored, prefix)
}

fn extension_xml(stored: &gridcraft_model::ChartFormat, prefix: &str) -> String {
    extension_xml_with(stored, prefix, "")
}

fn extension_xml_with(stored: &gridcraft_model::ChartFormat, prefix: &str, media: &str) -> String {
    serde_json::to_string(stored)
        .map(|format| {
            format!(
                "<{prefix}:extLst><{prefix}:ext uri=\"{{CE01AC23-6FC7-453A-BE98-475249444346}}\" xmlns:gc=\"urn:gridcraft:chart-format:1\"><gc:format>{}</gc:format>{media}</{prefix}:ext></{prefix}:extLst>",
                esc(&format)
            )
        })
        .unwrap_or_default()
}

/// The GridCraft extension for a classic chart part. Pictures no native element wrote (a hidden
/// legend, an undrawn element) stay recoverable, but not base64-inlined in the chart part: each
/// is written as a package media part through `sink` and referenced from the extension's
/// `gc:media` sidecar, so the chart part is bounded by the same media limits as native fills.
fn format_extension_classic(format: &gridcraft_model::ChartFormat, prefix: &str, sink: &mut TrackingSink<'_>) -> String {
    let mut stored = format.clone();
    clear_pictures(&mut stored, Some(&sink.written));
    let mut media: Vec<(String, String)> = Vec::new();
    for_each_extension_picture(&mut stored, |location, picture| {
        let Some(fill) = picture.as_mut() else { return };
        if fill.data.is_empty() {
            return;
        }
        if let Some(rid) = sink.embed(fill) {
            // Only the bytes move to the media part: alpha, crop and tiling stay in the JSON
            // so the referenced fill restores the exact format.
            fill.data = std::sync::Arc::new(Vec::new());
            media.push((location.to_string(), rid));
        }
    });
    let mut sidecar = String::new();
    for (location, rid) in media {
        let _ = write!(sidecar, "<gc:media loc=\"{}\" r:embed=\"{}\"/>", esc_attr(&location), esc_attr(&rid));
    }
    extension_xml_with(&stored, prefix, &sidecar)
}

#[cfg(test)]
mod native_merge_tests {
    use super::*;

    #[test]
    fn omitted_native_axis_scale_values_preserve_extension_values() {
        let custom = gridcraft_model::ChartFormat {
            x_axis: gridcraft_model::ChartAxis {
                minimum: Some(2.0),
                maximum: Some(8.0),
                major_unit: Some(2.0),
                minor_unit: Some(0.5),
                logarithmic: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let root_xml = format!("<chartSpace>{}</chartSpace>", format_extension(&custom, "c"));
        let root = crate::xml::parse(root_xml.as_bytes()).unwrap();
        let plot =
            crate::xml::parse(b"<plotArea><catAx><axPos val=\"b\"/><scaling><orientation val=\"minMax\"/></scaling></catAx></plotArea>").unwrap();

        let loaded = read_format(&root, &plot, &mut [], None, &[], ChartKind::ColumnClustered, &Theme::default());

        assert_eq!(loaded.x_axis, custom.x_axis);
    }

    #[test]
    fn native_axis_reader_discards_non_finite_limits_and_invalid_units() {
        let root = crate::xml::parse(b"<chartSpace/>").unwrap();
        let plot = crate::xml::parse(
            b"<plotArea><catAx><axPos val=\"b\"/><scaling><min val=\"NaN\"/><max val=\"inf\"/></scaling><majorUnit val=\"0\"/><minorUnit val=\"-2\"/></catAx></plotArea>",
        )
        .unwrap();

        let loaded = read_format(&root, &plot, &mut [], None, &[], ChartKind::ColumnClustered, &Theme::default());

        assert_eq!(loaded.x_axis.minimum, None);
        assert_eq!(loaded.x_axis.maximum, None);
        assert_eq!(loaded.x_axis.major_unit, None);
        assert_eq!(loaded.x_axis.minor_unit, None);
    }

    #[test]
    fn custom_axis_reader_discards_non_finite_limits_and_invalid_units() {
        let custom = gridcraft_model::ChartFormat {
            x_axis: gridcraft_model::ChartAxis {
                minimum: Some(f64::INFINITY),
                maximum: Some(f64::NEG_INFINITY),
                major_unit: Some(0.0),
                minor_unit: Some(-1.0),
                ..Default::default()
            },
            y_axis: gridcraft_model::ChartAxis {
                minimum: Some(f64::NAN),
                maximum: Some(9.0),
                major_unit: Some(f64::INFINITY),
                minor_unit: Some(f64::NEG_INFINITY),
                ..Default::default()
            },
            ..Default::default()
        };
        let root_xml = format!("<chartSpace>{}</chartSpace>", format_extension(&custom, "c"));
        let root = crate::xml::parse(root_xml.as_bytes()).unwrap();

        let loaded = read_custom_format(&root, None).unwrap();

        assert_eq!(loaded.x_axis, gridcraft_model::ChartAxis::default());
        assert_eq!(loaded.y_axis.maximum, Some(9.0));
        assert_eq!(loaded.y_axis.minimum, None);
        assert_eq!(loaded.y_axis.major_unit, None);
        assert_eq!(loaded.y_axis.minor_unit, None);
    }

    #[test]
    fn native_reader_discards_chart_format_values_rejected_by_chart_set() {
        let root = crate::xml::parse(b"<chartSpace><spPr><ln w=\"266700\"/></spPr></chartSpace>").unwrap();
        let plot = crate::xml::parse(
            b"<plotArea><barChart><barDir val=\"col\"/><grouping val=\"clustered\"/><ser><idx val=\"0\"/><order val=\"0\"/><spPr><ln w=\"inf\"/></spPr><marker><symbol val=\"circle\"/><size val=\"73\"/><spPr><ln w=\"266700\"/></spPr></marker></ser><gapWidth val=\"NaN\"/><overlap val=\"500\"/></barChart></plotArea>",
        )
        .unwrap();
        let mut series = [Series::default()];

        let loaded = read_format(&root, &plot, &mut series, None, &[], ChartKind::ColumnClustered, &Theme::default());

        assert_eq!(loaded.gap_width, None);
        assert_eq!(loaded.overlap, None);
        assert_eq!(loaded.chart_area.border_width, None);
        let series = loaded.series.get(&0).unwrap();
        assert_eq!(series.border_width, None);
        assert_eq!(series.marker_size, None);
        assert_eq!(series.marker_border_width, None);
    }

    #[test]
    fn custom_reader_discards_chart_format_values_rejected_by_chart_set() {
        let custom = gridcraft_model::ChartFormat {
            x_axis: gridcraft_model::ChartAxis {
                minimum: Some(-1e101),
                maximum: Some(8.0),
                major_unit: Some(1e101),
                minor_unit: Some(0.0),
                number_format: Some("x".repeat(257)),
                major_tick: Some("invalid".into()),
                ..Default::default()
            },
            legend_position: Some([2.0, 0.5]),
            gap_width: Some(501.0),
            overlap: Some(101.0),
            chart_area: gridcraft_model::ChartSurface { border_width: Some(21.0), ..Default::default() },
            text: [("title".to_string(), gridcraft_model::ChartTextFormat { size: Some(145.0), name: Some("x".repeat(257)), ..Default::default() })]
                .into_iter()
                .collect(),
            series: [(
                0,
                gridcraft_model::ChartSeriesFormat {
                    line_width: Some(21.0),
                    border_width: Some(f32::INFINITY),
                    marker_size: Some(1.0),
                    marker_border_width: Some(21.0),
                    marker: Some("invalid".into()),
                    ..Default::default()
                },
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let root_xml = format!("<chartSpace>{}</chartSpace>", format_extension(&custom, "c"));
        let root = crate::xml::parse(root_xml.as_bytes()).unwrap();

        let loaded = read_custom_format(&root, None).unwrap();

        assert_eq!(loaded.x_axis.minimum, None);
        assert_eq!(loaded.x_axis.maximum, Some(8.0));
        assert_eq!(loaded.x_axis.major_unit, None);
        assert_eq!(loaded.x_axis.minor_unit, None);
        assert_eq!(loaded.x_axis.number_format, None);
        assert_eq!(loaded.x_axis.major_tick, None);
        assert_eq!(loaded.legend_position, None);
        assert_eq!(loaded.gap_width, None);
        assert_eq!(loaded.overlap, None);
        assert_eq!(loaded.chart_area.border_width, None);
        assert!(loaded.text.is_empty());
        assert_eq!(loaded.series.get(&0), None);
    }

    #[test]
    fn native_scheme_and_system_solid_colors_resolve_against_the_workbook_theme() {
        let mut theme = Theme::default();
        theme.colors[4] = 0x112233; // accent1
        let point = read_point_format(
            &crate::xml::parse(
                b"<dPt><idx val=\"0\"/><spPr><solidFill><schemeClr val=\"accent1\"><alpha val=\"50000\"/></schemeClr></solidFill><ln><solidFill><sysClr lastClr=\"778899\"/></solidFill></ln></spPr></dPt>",
            )
            .unwrap(),
            &theme,
        )
        .expect("a point whose only override is a scheme fill is not discarded");
        assert_eq!(point.fill_color, Some([0x11, 0x22, 0x33, 128]), "theme color with its alpha preserved");
        assert_eq!(point.line_color, Some([0x77, 0x88, 0x99, 255]), "system color resolved through lastClr");

        let text = read_text_props(&crate::xml::parse(b"<rPr><solidFill><schemeClr val=\"accent1\"/></solidFill></rPr>").unwrap(), None, &theme);
        assert_eq!(text.color, Some([0x11, 0x22, 0x33, 255]));
        let surface = read_surface(Some(&crate::xml::parse(b"<spPr><solidFill><sysClr lastClr=\"ABCDEF\"/></solidFill></spPr>").unwrap()), &theme);
        assert_eq!(surface.fill, Some([0xAB, 0xCD, 0xEF, 255]));
    }

    #[test]
    fn explicit_native_default_strokes_replace_stored_strokes() {
        let custom = gridcraft_model::ChartFormat {
            horizontal_gridline: gridcraft_model::ChartStroke { color: Some([255, 0, 0, 255]), width: Some(3.0) },
            vertical_gridline: gridcraft_model::ChartStroke { color: Some([255, 0, 0, 255]), width: Some(3.0) },
            x_axis: gridcraft_model::ChartAxis {
                line: gridcraft_model::ChartStroke { color: Some([0, 0, 255, 255]), width: Some(5.0) },
                ..Default::default()
            },
            ..Default::default()
        };
        let root_xml = format!("<chartSpace>{}</chartSpace>", format_extension(&custom, "c"));
        let root = crate::xml::parse(root_xml.as_bytes()).unwrap();
        let plot = crate::xml::parse(
            b"<plotArea><catAx><axPos val=\"b\"/><majorGridlines><spPr><ln w=\"12700\"><solidFill><srgbClr val=\"D9D9D9\"/></solidFill></ln></spPr></majorGridlines><spPr><ln w=\"12700\"><solidFill><srgbClr val=\"D9D9D9\"/></solidFill></ln></spPr></catAx><valAx><axPos val=\"l\"/><majorGridlines><spPr><ln w=\"12700\"><solidFill><srgbClr val=\"D9D9D9\"/></solidFill></ln></spPr></majorGridlines></valAx></plotArea>",
        )
        .unwrap();

        let loaded = read_format(&root, &plot, &mut [], None, &[], ChartKind::ColumnClustered, &Theme::default());

        assert_eq!(loaded.vertical_gridline, gridcraft_model::ChartStroke::default(), "native grey/1pt replaces the stored red/3pt");
        assert_eq!(loaded.horizontal_gridline, gridcraft_model::ChartStroke::default(), "native grey/1pt replaces the stored red/3pt");
        assert_eq!(loaded.x_axis.line.color, None, "native grey axis line clears the stored blue colour");
    }

    #[test]
    fn imported_nested_label_text_sizes_are_clamped_to_the_validator_limit() {
        let oversized = || gridcraft_model::ChartTextFormat { size: Some(200.0), ..Default::default() };
        let labels = gridcraft_model::ChartDataLabels {
            text: oversized(),
            points: [(0u16, gridcraft_model::ChartPointLabels { text: oversized(), ..Default::default() })].into_iter().collect(),
            ..Default::default()
        };
        let custom = gridcraft_model::ChartFormat {
            data_label_options: Some(labels.clone()),
            series: [(0usize, gridcraft_model::ChartSeriesFormat { data_labels: Some(labels), ..Default::default() })].into_iter().collect(),
            ..Default::default()
        };
        let root_xml = format!("<chartSpace>{}</chartSpace>", format_extension(&custom, "c"));
        let root = crate::xml::parse(root_xml.as_bytes()).unwrap();
        let plot = crate::xml::parse(
            b"<plotArea><barChart><barDir val=\"col\"/><grouping val=\"clustered\"/><ser><idx val=\"0\"/><order val=\"0\"/></ser></barChart></plotArea>",
        )
        .unwrap();
        let mut series = [Series::default()];

        let loaded = read_format(&root, &plot, &mut series, None, &[], ChartKind::ColumnClustered, &Theme::default());

        let options = loaded.data_label_options.as_ref().unwrap();
        assert_eq!(options.text.size, Some(144.0), "chart-wide label text is clamped");
        assert_eq!(options.points[&0].text.size, Some(144.0), "point label text is clamped");
        let series_labels = loaded.series[&0].data_labels.as_ref().unwrap();
        assert_eq!(series_labels.text.size, Some(144.0), "series label text is clamped");
        assert_eq!(series_labels.points[&0].text.size, Some(144.0), "series point label text is clamped");
    }

    #[test]
    fn native_surface_merges_only_components_present_in_xml() {
        let mut surface = gridcraft_model::ChartSurface {
            fill: Some([10, 20, 30, 255]),
            border: Some([40, 50, 60, 255]),
            border_width: Some(3.0),
            effects: Default::default(),
            gradient: Default::default(),
            pattern: Default::default(),
            picture: Default::default(),
        };
        let native = crate::xml::parse(b"<spPr><ln w=\"25400\"/></spPr>").unwrap();

        merge_native_surface(&mut surface, Some(&native), &Theme::default());

        assert_eq!(surface.fill, Some([10, 20, 30, 255]));
        assert_eq!(surface.border, Some([40, 50, 60, 255]));
        assert_eq!(surface.border_width, Some(2.0));
    }

    #[test]
    fn native_no_fill_border_keeps_extension_color_and_hides_width() {
        let color = [40, 50, 60, 255];
        let mut surface = gridcraft_model::ChartSurface { border: Some(color), border_width: Some(3.0), ..Default::default() };
        let native = crate::xml::parse(b"<spPr><ln w=\"0\"><noFill/></ln></spPr>").unwrap();

        merge_native_surface(&mut surface, Some(&native), &Theme::default());

        assert_eq!(surface.border, Some(color));
        assert_eq!(surface.border_width, Some(0.0));
    }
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

/// The sheet and range a same-workbook reference (`Sheet1!$B$2:$B$9`) names.
fn ref_target(wb: &Workbook, sheet_idx: usize, f: &str) -> Option<(usize, RangeRef)> {
    let e = gridcraft_formula::parse(f).ok()?;
    let Expr::Ref(r) = e else { return None };
    let si = match &r.sheet {
        SheetSel::Current => sheet_idx,
        SheetSel::Named(n) => wb.sheet_index(n)?,
        SheetSel::Span(..) => return None,
    };
    Some((si, r.range()))
}

/// Values of a same-workbook reference (`Sheet1!$B$2:$B$9`), row-major.
pub(crate) fn ref_values(wb: &Workbook, sheet_idx: usize, f: &str) -> Option<Vec<Value>> {
    let (si, mut range) = ref_target(wb, sheet_idx, f)?;
    let sheet = wb.sheet(si)?;
    // Whole columns/rows: cut the far end at the used range. The start stays put, so point indices keep matching the reference.
    if let Some(u) = sheet.used_range() {
        if range.is_full_cols() {
            range.end.row = range.end.row.min(u.end.row.max(range.start.row));
        }
        if range.is_full_rows() {
            range.end.col = range.end.col.min(u.end.col.max(range.start.col));
        }
    }
    if range.count() > MAX_CACHE {
        return None;
    }
    Some(range.iter().map(|c| sheet.value(c)).collect())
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
/// A chart reference that is a name: its sheet when qualified (`Sheet1!Sales`), the bare
/// name, and the definition formulas would find from sheet `si` (none when undefined). `None`
/// when it isn't a name, or names a sheet the workbook doesn't have.
fn chart_name<'a>(wb: &'a Workbook, si: usize, f: &str) -> Option<(Option<usize>, String, Option<&'a DefinedName>)> {
    let Ok(Expr::Name(n)) = gridcraft_formula::parse(f.trim()) else { return None };
    // The parser has already unquoted the sheet (`'Bob''s'!Name` → `Bob's!Name`, #2012): split
    // at the last `!` (`'a!b'!Name`) and keep the name as is (`' Sales '` keeps its spaces).
    match n.rsplit_once('!') {
        Some((s, bare)) => {
            let i = wb.sheet_index(s)?;
            Some((Some(i), bare.to_string(), wb.name(bare, i)))
        }
        None => {
            let def = wb.name(&n, si);
            Some((None, n, def))
        }
    }
}

/// A chart reference for `<c:f>`. Excel needs a name qualified there: with a bare `Name` it
/// draws the whole chart blank, with no repair prompt (observed in Excel for Windows,
/// Microsoft 365). A workbook-scoped name is written `[0]!Name`, as Excel writes it, a
/// sheet-scoped one `Sheet!Name`; an undefined name gets `[0]!`, as the file it came from had.
fn chart_ref_to_file(wb: &Workbook, si: usize, f: &str) -> String {
    let on_sheet = |i: usize, n: &str| wb.sheet(i).map(|sh| format!("{}!{n}", gridcraft_formula::quote_sheet(&sh.name)));
    match chart_name(wb, si, f) {
        Some((Some(i), n, _)) => on_sheet(i, &n).unwrap_or_else(|| crate::fmla::text_to_file(f)),
        Some((None, n, def)) => def.and_then(|d| d.scope).and_then(|i| on_sheet(i, &n)).unwrap_or_else(|| format!("{THIS_BOOK}{n}")),
        None => crate::fmla::text_to_file(f),
    }
}

/// A series name that refers to a defined name (as opposed to literal text that parses as one).
fn is_defined_name(wb: &Workbook, si: usize, f: &str) -> bool {
    chart_name(wb, si, f).is_some_and(|(_, _, d)| d.is_some())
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
    let mut s = format!("<c:cat><c:multiLvlStrRef><c:f>{}</c:f><c:multiLvlStrCache><c:ptCount val=\"{n}\"/>", esc(&crate::fmla::text_to_file(f)));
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

/// `<c:dPt>` with children in schema order: idx, marker, spPr. Only the properties the point
/// states are emitted.
fn point_xml(index: u16, point: &gridcraft_model::ChartPointFormat) -> String {
    let mut x = format!("<c:dPt><c:idx val=\"{index}\"/>");
    if point.marker.is_some() || point.marker_size.is_some() {
        x.push_str("<c:marker>");
        if let Some(marker) = &point.marker {
            let marker = match marker.as_str() {
                "none" => "none",
                "circle" => "circle",
                "square" => "square",
                "diamond" => "diamond",
                "triangle" => "triangle",
                "cross" | "x" => "x",
                "plus" => "plus",
                "star" => "star",
                "dash" => "dash",
                _ => "circle",
            };
            let _ = write!(x, "<c:symbol val=\"{marker}\"/>");
        }
        if let Some(size) = point.marker_size.filter(|size| size.is_finite()) {
            let _ = write!(x, "<c:size val=\"{}\"/>", size.round().clamp(2.0, 72.0) as u32);
        }
        x.push_str("</c:marker>");
    }
    if point.pattern.is_some() || point.gradient.is_some() || point.fill_color.is_some() || point.line_color.is_some() || point.line_width.is_some() {
        x.push_str("<c:spPr>");
        // One fill slot, in precedence order: a pattern, a gradient, then a solid fill.
        if let Some(pattern) = point.pattern.as_ref().and_then(pattern_xml) {
            x.push_str(&pattern);
        } else {
            match point.gradient.as_ref().and_then(|gradient| gradient.sanitized()) {
                Some(gradient) => x.push_str(&gradient_xml(&gradient)),
                None => {
                    if let Some(fill) = point.fill_color {
                        let _ = write!(x, "<a:solidFill>{}</a:solidFill>", rgba_xml(fill));
                    }
                }
            }
        }
        if point.line_color.is_some() || point.line_width.is_some() {
            x.push_str("<a:ln");
            if let Some(width) = point.line_width.filter(|width| width.is_finite()) {
                let emu = (f64::from(width) * 12700.0).round().clamp(0.0, 20_116_800.0) as u32;
                let _ = write!(x, " w=\"{emu}\"");
            }
            if let Some(line) = point.line_color {
                let _ = write!(x, "><a:solidFill>{}</a:solidFill></a:ln>", rgba_xml(line));
            } else {
                x.push_str("/>");
            }
        }
        x.push_str("</c:spPr>");
    }
    x.push_str("</c:dPt>");
    x
}

/// Native series styling; the GridCraft extension retains properties not represented here.
fn series_format_xml(spec: &gridcraft_model::ChartSeriesFormat, idx: usize, g: G, color: Option<&str>, sink: &mut dyn PictureSink) -> String {
    let mut x = String::new();
    let c = color.map(str::to_owned).unwrap_or_else(|| format!("<a:schemeClr val=\"accent{}\"/>", idx % 6 + 1));
    let width = if matches!(g, G::Bar { .. } | G::Area { .. }) { spec.border_width.unwrap_or(0.0) } else { spec.line_width.unwrap_or(2.25) };
    let picture = spec
        .picture
        .clone()
        .and_then(|picture| picture.sanitized())
        .and_then(|picture| sink.embed(&picture).map(|rid| blip_fill_xml(&picture, &rid)));
    let fill = match picture {
        Some(blip) => blip,
        None => match spec.pattern.as_ref().and_then(pattern_xml) {
            Some(pattern) => pattern,
            None => match spec.gradient.as_ref().and_then(|gradient| gradient.sanitized()) {
                Some(gradient) => gradient_xml(&gradient),
                None => format!("<a:solidFill>{}</a:solidFill>", spec.fill_color.map(rgba_xml).unwrap_or_else(|| c.clone())),
            },
        },
    };
    let line = spec.line_color.map(rgba_xml).unwrap_or_else(|| c.clone());
    let _ = write!(x, "<c:spPr>{fill}<a:ln w=\"{}\">", (width * 12700.0).round() as u32);
    if spec.no_line || width == 0.0 || (g == (G::Scatter { lines: false }) && spec.line_width.is_none()) {
        x.push_str("<a:noFill/>");
    } else if matches!(g, G::Bar { .. } | G::Area { .. }) && spec.line_color.is_none() {
        x.push_str("<a:solidFill><a:srgbClr val=\"262626\"/></a:solidFill>");
    } else {
        let _ = write!(x, "<a:solidFill>{line}</a:solidFill>");
    }
    // Solid is the default; omit it so a series without a modelled dash emits none.
    if spec.dashed {
        x.push_str("<a:prstDash val=\"dash\"/>");
    }
    x.push_str("</a:ln>");
    x.push_str(&effects_xml(&spec.effects));
    x.push_str("</c:spPr>");
    if matches!(g, G::Line { .. } | G::Scatter { .. }) {
        // Styling a line must retain its marker-free default. Markers are opt-in on
        // ScatterLines, just as they are on a line chart without markers.
        let marker = spec.marker.as_deref().unwrap_or(if matches!(g, G::Line { markers: false, .. } | G::Scatter { lines: true }) {
            "none"
        } else {
            "circle"
        });
        let marker = match marker {
            "none" => "none",
            "circle" => "circle",
            "square" => "square",
            "diamond" => "diamond",
            "triangle" => "triangle",
            "cross" | "x" => "x",
            "plus" => "plus",
            "star" => "star",
            "dash" => "dash",
            _ => "circle",
        };
        let fill = if spec.marker_no_fill {
            "<a:noFill/>".into()
        } else {
            format!("<a:solidFill>{}</a:solidFill>", spec.marker_fill.map(rgba_xml).unwrap_or_else(|| c.clone()))
        };
        let border_width = spec.marker_border_width.or(spec.border_width).unwrap_or(if spec.marker_border_color.is_some() || spec.marker_no_fill {
            1.0
        } else {
            0.75
        });
        let border = if border_width == 0.0 {
            "<a:noFill/>".into()
        } else {
            format!(
                "<a:solidFill>{}</a:solidFill>",
                rgba_xml(spec.marker_border_color.unwrap_or(if spec.marker_no_fill { [38, 38, 38, 255] } else { [255, 255, 255, 255] }))
            )
        };
        let _ = write!(
            x,
            "<c:marker><c:symbol val=\"{marker}\"/><c:size val=\"{}\"/><c:spPr>{fill}<a:ln w=\"{}\">{border}</a:ln></c:spPr></c:marker>",
            spec.marker_size.unwrap_or(7.0).round() as u32,
            (border_width * 12700.0).round() as u32
        );
    }
    x
}
/// A stock series with a picture keeps the stock's no-line default; only explicit line settings
/// replace it. The generic series writer would add a solid line and hide the marker fallback.
fn stock_picture_xml(spec: &gridcraft_model::ChartSeriesFormat, sink: &mut dyn PictureSink) -> String {
    let picture = spec
        .picture
        .clone()
        .and_then(|picture| picture.sanitized())
        .and_then(|picture| sink.embed(&picture).map(|rid| blip_fill_xml(&picture, &rid)))
        .unwrap_or_default();
    let width = spec.line_width.unwrap_or(1.5);
    let mut x = format!("<c:spPr>{picture}<a:ln w=\"{}\">", (width * 12700.0).round() as u32);
    match spec.line_color {
        Some(color) if !spec.no_line && width > 0.0 => {
            let _ = write!(x, "<a:solidFill>{}</a:solidFill>", rgba_xml(color));
        }
        _ => x.push_str("<a:noFill/>"),
    }
    if spec.dashed {
        x.push_str("<a:prstDash val=\"dash\"/>");
    }
    x.push_str("</a:ln>");
    x.push_str(&effects_xml(&spec.effects));
    x.push_str("</c:spPr>");
    x
}

/// What a series' XML needs besides its group: how it is drawn and where its data lives.
#[derive(Clone, Copy)]
struct SeriesStyle<'a> {
    own: ChartKind,
    wb: &'a Workbook,
    si: usize,
    spec: Option<&'a gridcraft_model::ChartSeriesFormat>,
    stock_close: bool,
    /// Chart-level Data Labels toggle: disabled labels must not be re-enabled by native series
    /// flags, though the stored series content configuration is kept for a later re-enable.
    show_labels: bool,
}

/// Series `s` in group `g`, drawn as `style.own`: a line or scatter series keeps its own markers
/// or lines within its group.
fn series_xml(s: &Series, idx: usize, g: G, style: SeriesStyle<'_>, sink: &mut dyn PictureSink) -> String {
    let SeriesStyle { own, wb, si, spec, stock_close, show_labels } = style;
    let g = match (g, group_for(own)) {
        (G::Line { grouping, .. }, G::Line { markers, .. }) => G::Line { grouping, markers },
        (G::Scatter { .. }, mine @ G::Scatter { .. }) => mine,
        _ => g,
    };
    // These groups color individual slices or use stock-specific no-fill lines.
    // Keep their series overrides in the extension without flattening native styling.
    let stored = spec;
    // Pie, doughnut and stock series state only point overrides natively, unless a picture
    // fill needs a chart-part relationship the extension cannot carry.
    let has_picture = spec.is_some_and(|style| style.picture.clone().and_then(|picture| picture.sanitized()).is_some());
    let spec = spec.filter(|_| !matches!(g, G::Pie | G::Doughnut | G::Stock) || has_picture);
    let smooth = spec.and_then(|s| s.smooth).unwrap_or(s.smooth);
    let mut x = format!("<c:ser><c:idx val=\"{idx}\"/><c:order val=\"{idx}\"/>");
    if let Some(n) = &s.name {
        if is_ref(n) || is_defined_name(wb, si, n) {
            x.push_str(&str_data("tx", n, wb, si));
        } else {
            let _ = write!(x, "<c:tx><c:v>{}</c:v></c:tx>", esc(&literal_text(n)));
        }
    }
    let color = s.color.as_ref().and_then(|c: &Color| srgb(c, &wb.theme));
    if g == G::Stock && has_picture {
        let stock_spec = spec.cloned().unwrap_or_default();
        x.push_str(&stock_picture_xml(&stock_spec, sink));
    } else if let Some(spec) = spec {
        x.push_str(&series_format_xml(spec, idx, g, color.as_deref(), sink));
    } else {
        let line_like = matches!(g, G::Line { .. } | G::Radar | G::Scatter { lines: true });
        match (&color, line_like) {
            (Some(c), true) => {
                let _ = write!(x, "<c:spPr><a:ln w=\"28575\" cap=\"rnd\"><a:solidFill>{c}</a:solidFill><a:round/></a:ln></c:spPr>");
            }
            (Some(c), false) if g == (G::Scatter { lines: false }) => {
                let _ = write!(
                    x,
                    "<c:spPr><a:ln w=\"19050\"><a:noFill/></a:ln></c:spPr><c:marker><c:symbol val=\"circle\"/><c:size val=\"5\"/><c:spPr><a:solidFill>{c}</a:solidFill></c:spPr></c:marker>"
                );
            }
            (Some(c), false) => {
                let _ = write!(x, "<c:spPr><a:solidFill>{c}</a:solidFill></c:spPr>");
            }
            (None, _) if g == (G::Scatter { lines: false }) || g == G::Stock => x.push_str("<c:spPr><a:ln w=\"19050\"><a:noFill/></a:ln></c:spPr>"),
            _ => {}
        }
    }
    match g {
        G::Bar { .. } => x.push_str("<c:invertIfNegative val=\"0\"/>"),
        G::Stock if stock_close => x.push_str("<c:marker><c:symbol val=\"dash\"/><c:size val=\"6\"/></c:marker>"),
        G::Stock if has_picture => {
            let marker = spec.and_then(|style| style.marker.as_deref()).unwrap_or("none");
            let _ = write!(x, "<c:marker><c:symbol val=\"{marker}\"/><c:size val=\"5\"/></c:marker>");
        }
        G::Scatter { lines: false } if spec.is_none() && color.is_none() => {
            x.push_str("<c:marker><c:symbol val=\"circle\"/><c:size val=\"5\"/></c:marker>");
        }
        G::Line { markers: false, .. } | G::Scatter { lines: true } | G::Stock if spec.is_none() => {
            x.push_str("<c:marker><c:symbol val=\"none\"/></c:marker>")
        }
        G::Bubble => x.push_str("<c:invertIfNegative val=\"0\"/>"),
        _ => {}
    }
    // Per-point overrides follow the series marker (line, scatter, radar) or invertIfNegative
    // (bar, bubble), before dLbls and trendlines. Pie, doughnut and stock series state only
    // these overrides natively.
    let points = match g {
        G::Pie | G::Doughnut | G::Stock => stored,
        _ => spec,
    };
    if let Some(points) = points {
        for (index, point) in &points.points {
            if *point != gridcraft_model::ChartPointFormat::default() {
                x.push_str(&point_xml(*index, point));
            }
        }
    }
    // Series-owned label overrides go in this series' own `c:dLbls`, not the chart group's:
    // the group's point indices are shared by every series and cannot express a scoped delete.
    if let Some(style) = stored {
        x.push_str(&series_labels_xml(style, show_labels, sink));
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
                let _ = write!(x, "<c:smooth val=\"{}\"/>", smooth as u8);
            }
        }
        _ => {
            if let Some(c) = &s.categories {
                x.push_str(&cat_data(c, &s.values, wb, si));
            }
            x.push_str(&num_data("val", Some(&s.values), s.number_format.as_deref(), wb, si));
            if matches!(g, G::Line { .. }) {
                let _ = write!(x, "<c:smooth val=\"{}\"/>", smooth as u8);
            }
        }
    }
    x.push_str("</c:ser>");
    x
}

/// A series' own `c:dLbls`: its point overrides and (while chart labels are enabled) its explicit
/// content flags. Empty when the series has nothing native to state.
fn series_labels_xml(style: &gridcraft_model::ChartSeriesFormat, show_labels: bool, sink: &mut dyn PictureSink) -> String {
    let Some(labels) = style.data_labels.as_ref() else { return String::new() };
    if labels.points.is_empty()
        && labels.number_format.is_none()
        && !labels.number_format_linked
        && !text_has_props(&labels.text)
        && !(show_labels && !style.data_labels_inherit)
    {
        return String::new();
    }
    let mut body = String::new();
    for (index, label) in &labels.points {
        if *label == gridcraft_model::ChartPointLabels::default() {
            continue;
        }
        // While chart labels are off, only a point delete is safe to state natively: a show flag
        // would override the group's `showVal=0` in Excel. Stored point content stays in the
        // extension and returns when the master switch is re-enabled.
        if !show_labels && !label.delete {
            continue;
        }
        body.push_str(&point_labels_xml(*index, label, sink));
    }
    if labels.number_format_linked {
        body.push_str("<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/>");
    } else if let Some(number_format) = labels.number_format.as_deref().filter(|format| !format.is_empty()) {
        let _ = write!(body, "<c:numFmt formatCode=\"{}\" sourceLinked=\"0\"/>", esc_attr(number_format));
    }
    if text_has_props(&labels.text) {
        body.push_str(&text_txpr_with(Some(&labels.text), "c", sink));
    }
    // Explicit series flags override the chart group's content natively, so a reader that
    // ignores the GridCraft extension still sees them. While the chart-level Data Labels
    // toggle is off they are suppressed natively (the group writes `showVal=0`), keeping the
    // stored configuration in the extension so turning labels back on restores it; a
    // point-only block stays free of content flags and inherits the group's.
    if !style.data_labels_inherit && show_labels {
        let flags = [
            ("showLegendKey", labels.show_legend_key),
            ("showVal", labels.show_value),
            ("showCatName", labels.show_category_name),
            ("showSerName", labels.show_series_name),
            ("showPercent", labels.show_percentage),
            ("showBubbleSize", false),
        ];
        for (name, value) in flags {
            let _ = write!(body, "<c:{name} val=\"{}\"/>", u8::from(value));
        }
    }
    if body.is_empty() { String::new() } else { format!("<c:dLbls>{body}</c:dLbls>") }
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

/// A part's `c:txPr` carrying the role's explicit text properties, or empty when it has none.
pub(crate) fn text_txpr(style: Option<&gridcraft_model::ChartTextFormat>, prefix: &str) -> String {
    text_txpr_with(style, prefix, &mut NoPicture)
}

pub(crate) fn text_txpr_with(style: Option<&gridcraft_model::ChartTextFormat>, prefix: &str, sink: &mut dyn PictureSink) -> String {
    text_txpr_at(style, prefix, "", sink)
}

pub(crate) fn text_txpr_at(style: Option<&gridcraft_model::ChartTextFormat>, prefix: &str, location: &str, sink: &mut dyn PictureSink) -> String {
    let Some(style) = style else { return String::new() };
    if !text_has_props(style) {
        return String::new();
    }
    format!(
        "<{prefix}:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr>{}</a:pPr><a:endParaRPr lang=\"en-US\"/></a:p></{prefix}:txPr>",
        text_rpr_at(style, "defRPr", location, sink)
    )
}

/// An `a:rPr`/`a:defRPr` with only the properties the role sets, in schema order.
fn text_rpr(style: &gridcraft_model::ChartTextFormat, tag: &str, sink: &mut dyn PictureSink) -> String {
    text_rpr_at(style, tag, "", sink)
}

fn text_rpr_at(style: &gridcraft_model::ChartTextFormat, tag: &str, location: &str, sink: &mut dyn PictureSink) -> String {
    let mut attrs = String::new();
    if let Some(size) = style.size.filter(|size| size.is_finite()) {
        let _ = write!(attrs, " sz=\"{}\"", (size * 100.0).round() as i64);
    }
    if let Some(bold) = style.bold {
        let _ = write!(attrs, " b=\"{}\"", u8::from(bold));
    }
    if let Some(italic) = style.italic {
        let _ = write!(attrs, " i=\"{}\"", u8::from(italic));
    }
    if let Some(caps) = style.caps {
        attrs.push_str(if caps { " cap=\"all\"" } else { " cap=\"none\"" });
    }
    let mut inner = String::new();
    if style.fill_choice == Some(gridcraft_model::ChartTextFill::None) {
        // An explicit No Fill wins over any stored colour/fill fields, matching the model renderer.
        inner.push_str("<a:noFill/>");
    } else if let Some(picture) = style.picture.clone().and_then(|picture| picture.sanitized())
        && let Some(rid) = sink.embed_at(location, &picture)
    {
        inner.push_str(&blip_fill_xml(&picture, &rid));
    } else if let Some(pattern) = style.pattern.as_ref().and_then(pattern_xml) {
        inner.push_str(&pattern);
    } else {
        match style.gradient.as_ref().and_then(|gradient| gradient.sanitized()) {
            Some(gradient) => inner.push_str(&gradient_xml(&gradient)),
            None => {
                if let Some(color) = style.color {
                    let _ = write!(inner, "<a:solidFill>{}</a:solidFill>", rgba_xml(color));
                }
            }
        }
    }
    inner.push_str(&effects_xml(&style.effects));
    if inner.is_empty() { format!("<a:{tag}{attrs}/>") } else { format!("<a:{tag}{attrs}>{inner}</a:{tag}>") }
}

/// Whether a role sets any text property the native DrawingML can carry.
pub(crate) fn text_has_props(style: &gridcraft_model::ChartTextFormat) -> bool {
    style.size.is_some()
        || style.bold.is_some()
        || style.italic.is_some()
        || style.caps.is_some()
        || style.color.is_some()
        || style.fill_choice.is_some()
        || style.gradient.is_some()
        || style.pattern.is_some()
        || style.picture.is_some()
        || !style.effects.is_default()
}

/// One point's `c:dLbl`: its index, then either the delete switch or the explicit content and
/// look that differ from the chart group. Absent flags are left out so they inherit.
fn point_labels_xml(index: u16, label: &gridcraft_model::ChartPointLabels, sink: &mut dyn PictureSink) -> String {
    let mut s = format!("<c:dLbl><c:idx val=\"{index}\"/>");
    if label.delete {
        s.push_str("<c:delete val=\"1\"/></c:dLbl>");
        return s;
    }
    if label.number_format_linked {
        s.push_str("<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/>");
    } else if let Some(number_format) = label.number_format.as_deref().filter(|format| !format.is_empty()) {
        let _ = write!(s, "<c:numFmt formatCode=\"{}\" sourceLinked=\"0\"/>", esc_attr(number_format));
    }
    s.push_str(&surface_xml_with(&label.fill, "c", sink));
    if text_has_props(&label.text) {
        s.push_str(&text_txpr_with(Some(&label.text), "c", sink));
    }
    if let Some(position) = label.position.as_deref().and_then(label_position_to_xml) {
        let _ = write!(s, "<c:dLblPos val=\"{position}\"/>");
    }
    let flags = [
        ("showLegendKey", label.show_legend_key),
        ("showVal", label.show_value),
        ("showCatName", label.show_category_name),
        ("showSerName", label.show_series_name),
        ("showPercent", label.show_percentage),
    ];
    for (name, value) in flags {
        if let Some(value) = value {
            let _ = write!(s, "<c:{name} val=\"{}\"/>", u8::from(value));
        }
    }
    s.push_str("</c:dLbl>");
    s
}

fn dlbls(ch: &Chart, sink: &mut dyn PictureSink) -> String {
    let show = ch.data_labels;
    let options = ch.format.data_label_options.as_ref().filter(|_| show);
    // Build the effective text once. Serializing the role first would register its picture with
    // the sink even when the options' text overrides that picture with a colour: the XML would
    // carry no picture but the extension would claim the payload was written natively.
    let mut text = ch.format.text.get("data_labels").cloned().unwrap_or_default();
    if let Some(options) = options {
        merge_text_props(&mut text, &options.text);
    }
    let role_txpr = if text_has_props(&text) { text_txpr_with(Some(&text), "c", sink) } else { String::new() };
    let mut s = String::from("<c:dLbls>");
    match options {
        Some(options) => {
            // Per-point entries precede the chart-group formatting in CT_DLbls.
            for (index, label) in &options.points {
                if *label != gridcraft_model::ChartPointLabels::default() {
                    s.push_str(&point_labels_xml(*index, label, sink));
                }
            }
            if options.number_format_linked {
                s.push_str("<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/>");
            } else if let Some(number_format) = options.number_format.as_deref().filter(|format| !format.is_empty()) {
                let _ = write!(s, "<c:numFmt formatCode=\"{}\" sourceLinked=\"0\"/>", esc_attr(number_format));
            }
            s.push_str(&surface_xml_with(&options.fill, "c", sink));
            // The effective text was serialized once above, so the sink only sees the picture
            // that actually appears in the XML.
            s.push_str(&role_txpr);
            if let Some(position) = options.position.as_deref().and_then(label_position_to_xml) {
                let _ = write!(s, "<c:dLblPos val=\"{position}\"/>");
            }
            let flags = [
                ("showLegendKey", options.show_legend_key),
                ("showVal", options.show_value),
                ("showCatName", options.show_category_name),
                ("showSerName", options.show_series_name),
                ("showPercent", options.show_percentage),
                ("showBubbleSize", false),
            ];
            for (name, value) in flags {
                let _ = write!(s, "<c:{name} val=\"{}\"/>", u8::from(value));
            }
            if let Some(separator) = &options.separator {
                let _ = write!(s, "<c:separator>{}</c:separator>", esc(separator));
            }
        }
        None => {
            let _ = write!(
                s,
                "{role_txpr}<c:showLegendKey val=\"0\"/><c:showVal val=\"{}\"/><c:showCatName val=\"0\"/><c:showSerName val=\"0\"/><c:showPercent val=\"0\"/><c:showBubbleSize val=\"0\"/>",
                u8::from(show)
            );
        }
    }
    s.push_str("</c:dLbls>");
    s
}

/// Group `g` of `series`, each drawn as its kind in `kinds` (by series index).
#[allow(clippy::too_many_arguments)]
fn group_xml(
    g: G,
    series: &[(usize, &Series)],
    kinds: &[ChartKind],
    ch: &Chart,
    axes: (u32, u32),
    wb: &Workbook,
    si: usize,
    sink: &mut dyn PictureSink,
) -> String {
    // A series-level line override must not change the marker/line defaults of its siblings.
    // Both scatter kinds use the same native container; series_xml encodes each line explicitly.
    let sers: String = series
        .iter()
        .enumerate()
        .map(|(position, (i, s))| {
            series_xml(
                s,
                *i,
                g,
                SeriesStyle {
                    own: kinds.get(*i).copied().unwrap_or(ChartKind::ColumnClustered),
                    wb,
                    si,
                    spec: ch.format.series.get(i),
                    stock_close: g == G::Stock && position + 1 == series.len(),
                    show_labels: ch.data_labels,
                },
                sink,
            )
        })
        .collect();
    let dl = dlbls(ch, sink);
    let ax = format!("<c:axId val=\"{}\"/><c:axId val=\"{}\"/>", axes.0, axes.1);
    match g {
        G::Bar { bar, grouping } => {
            let overlap = ch
                .format
                .overlap
                .map(|n| format!("<c:overlap val=\"{}\"/>", n.round() as i32))
                .unwrap_or_else(|| if grouping == "clustered" { String::new() } else { "<c:overlap val=\"100\"/>".into() });
            let gap = ch.format.gap_width.unwrap_or(150.0).round() as u32;
            format!(
                "<c:barChart><c:barDir val=\"{}\"/><c:grouping val=\"{grouping}\"/><c:varyColors val=\"0\"/>{sers}{dl}<c:gapWidth val=\"{gap}\"/>{overlap}{ax}</c:barChart>",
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

fn title_xml(t: &str, style: Option<&gridcraft_model::ChartTextFormat>, sink: &mut dyn PictureSink) -> String {
    let mut s = String::from("<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/>");
    // Excel reads the displayed title's colour and weight from the run properties, not from
    // `c:txPr`; write both so the native surface and our own reader agree.
    let run = style.filter(|style| text_has_props(style)).map(|style| text_rpr(style, "rPr", sink)).unwrap_or_default();
    for line in t.split('\n') {
        let _ = write!(s, "<a:p><a:pPr><a:defRPr/></a:pPr><a:r>{run}<a:t>{}</a:t></a:r></a:p>", esc(line));
    }
    s.push_str("</c:rich></c:tx><c:overlay val=\"0\"/>");
    s.push_str(&text_txpr_with(style, "c", sink));
    s.push_str("</c:title>");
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
}

/// Writes supported primary-axis options; secondary axes keep native automatic defaults.
fn axis_xml(a: &Ax<'_>, chart: &Chart, sink: &mut dyn PictureSink) -> String {
    let automatic = gridcraft_model::ChartAxis::default();
    let options = if a.id > 2 {
        &automatic
    } else if matches!(a.pos, "b" | "t") {
        &chart.format.x_axis
    } else {
        &chart.format.y_axis
    };
    let mut s = format!("<c:{0}><c:axId val=\"{1}\"/><c:scaling>", if a.cat { "catAx" } else { "valAx" }, a.id,);
    if options.logarithmic && !a.cat {
        s.push_str("<c:logBase val=\"10\"/>");
    }
    let _ = write!(s, "<c:orientation val=\"{}\"/>", if options.reversed { "maxMin" } else { "minMax" });
    if !a.cat {
        if let Some(v) = options.maximum {
            let _ = write!(s, "<c:max val=\"{v}\"/>");
        }
        if let Some(v) = options.minimum {
            let _ = write!(s, "<c:min val=\"{v}\"/>");
        }
    }
    let _ = write!(s, "</c:scaling><c:delete val=\"{}\"/><c:axPos val=\"{}\"/>", a.delete as u8, a.pos);
    let scatter = matches!(chart.kind, ChartKind::Scatter | ChartKind::ScatterLines | ChartKind::Bubble);
    // A scatter or bubble value axis lying along the bottom or top is the *horizontal* axis even
    // though it is not a category axis; a horizontal bar chart's value axis stays in the Y roles.
    let x_roles = a.cat || (scatter && matches!(a.pos, "b" | "t"));
    let category_grid = if scatter { matches!(a.pos, "b" | "t") } else { a.cat };
    if a.grid || (a.id <= 2 && category_grid && chart.format.vertical_gridlines) {
        // Stroke names follow visual orientation; visibility remains category/value-role based.
        let style = if matches!(a.pos, "b" | "t") { &chart.format.vertical_gridline } else { &chart.format.horizontal_gridline };
        let sp = surface_xml_with(&gridcraft_model::ChartSurface { border: style.color, border_width: style.width, ..Default::default() }, "c", sink);
        if sp.is_empty() {
            s.push_str("<c:majorGridlines/>");
        } else {
            let _ = write!(s, "<c:majorGridlines>{sp}</c:majorGridlines>");
        }
    }
    if let Some(t) = a.title {
        let role = if x_roles { "x_axis_title" } else { "y_axis_title" };
        s.push_str(&title_xml(t, chart.format.text.get(role), sink));
    }
    let _ = write!(
        s,
        "<c:numFmt formatCode=\"{}\" sourceLinked=\"{}\"/><c:majorTickMark val=\"{}\"/><c:minorTickMark val=\"{}\"/><c:tickLblPos val=\"nextTo\"/>",
        esc_attr(options.number_format.as_deref().unwrap_or("General")),
        if options.number_format.is_some() { 0 } else { 1 },
        esc_attr(options.major_tick.as_deref().unwrap_or("none")),
        esc_attr(options.minor_tick.as_deref().unwrap_or("none")),
    );
    s.push_str(&surface_xml_with(
        &gridcraft_model::ChartSurface { border: options.line.color, border_width: options.line.width, ..Default::default() },
        "c",
        sink,
    ));
    if a.id <= 2 {
        let role = if x_roles { "x_axis" } else { "y_axis" };
        s.push_str(&text_txpr_with(chart.format.text.get(role), "c", sink));
    }
    let _ = write!(s, "<c:crossAx val=\"{}\"/><c:crosses val=\"{}\"/>", a.cross, if a.crosses_max { "max" } else { "autoZero" });
    if a.cat {
        s.push_str("<c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"0\"/></c:catAx>");
    } else {
        s.push_str("<c:crossBetween val=\"between\"/>");
        if let Some(v) = options.major_unit.filter(|_| !options.logarithmic) {
            let _ = write!(s, "<c:majorUnit val=\"{v}\"/>");
        }
        if let Some(v) = options.minor_unit.filter(|_| !options.logarithmic) {
            let _ = write!(s, "<c:minorUnit val=\"{v}\"/>");
        }
        if let Some(unit) = options.display_unit.filter(|unit| unit.is_finite() && *unit > 0.0) {
            match builtin_unit_name(unit) {
                Some(name) => {
                    let _ = write!(s, "<c:dispUnits><c:builtInUnit val=\"{name}\"/>");
                }
                None => {
                    let _ = write!(s, "<c:dispUnits><c:custUnit val=\"{}\"/>", num(unit));
                }
            }
            if options.display_unit_label {
                s.push_str("<c:dispUnitsLbl/>");
            }
            s.push_str("</c:dispUnits>");
        }
        s.push_str("</c:valAx>");
    }
    s
}

/// A PivotChart link without the workbook in brackets: `[Book.xlsx]Sheet2!PT` → `Sheet2!PT`.
fn strip_book(link: &str) -> &str {
    link.strip_prefix('[').and_then(|r| r.split_once(']')).map_or(link, |(_, rest)| rest)
}

/// Chart part XML for a model chart on sheet `si`.
#[cfg(test)]
pub fn write_chart(wb: &Workbook, si: usize, ch: &Chart, book_name: &str) -> String {
    write_chart_with_media(wb, si, ch, book_name, &mut PictureRids::new())
}

/// Chart part XML for a model chart on sheet `si`, writing picture-fill media through `sink`.
pub(crate) fn write_chart_with_media(wb: &Workbook, si: usize, ch: &Chart, book_name: &str, sink: &mut dyn PictureSink) -> String {
    let mut sink = TrackingSink { inner: sink, written: std::collections::HashSet::new() };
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
            s.push_str(&title_xml(t, ch.format.text.get("title"), &mut sink));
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
    if primary.is_empty() {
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
        s.push_str(&group_xml(*g, members, &kinds, ch, (1, 2), wb, si, &mut sink));
    }
    for (g, members) in &sec {
        s.push_str(&group_xml(*g, members, &kinds, ch, (3, 4), wb, si, &mut sink));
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
    if primary_axes != Axes::None {
        s.push_str(&axis_xml(
            &Ax { cat, id: 1, cross: 2, pos: cat_pos, delete: false, grid: false, title: ch.x_title.as_deref(), crosses_max: false },
            ch,
            &mut sink,
        ));
        s.push_str(&axis_xml(
            &Ax { cat: false, id: 2, cross: 1, pos: val_pos, delete: false, grid: ch.gridlines, title: ch.y_title.as_deref(), crosses_max: false },
            ch,
            &mut sink,
        ));
    }
    // The secondary axes: their categories (or x values) hidden, their values on the far side.
    let (cat, cat_pos, val_pos) = match family(&sec) {
        Axes::None => (true, "", ""),
        Axes::Values => (false, "b", "r"),
        Axes::Horizontal => (true, "l", "t"),
        Axes::Category => (true, "b", "r"),
    };
    if !cat_pos.is_empty() {
        s.push_str(&axis_xml(&Ax { cat, id: 3, cross: 4, pos: cat_pos, delete: true, grid: false, title: None, crosses_max: false }, ch, &mut sink));
        s.push_str(&axis_xml(
            &Ax { cat: false, id: 4, cross: 3, pos: val_pos, delete: false, grid: false, title: None, crosses_max: true },
            ch,
            &mut sink,
        ));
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
    s.push_str(&surface_xml_at(&ch.format.plot_area, "c", "plot_area", &mut sink));
    s.push_str("</c:plotArea>");
    let pos = match ch.legend {
        LegendPos::None => None,
        LegendPos::Bottom => Some("b"),
        LegendPos::Top => Some("t"),
        LegendPos::Left => Some("l"),
        LegendPos::Right => Some("r"),
    };
    if let Some(p) = pos {
        let _ = write!(
            s,
            "<c:legend><c:legendPos val=\"{p}\"/><c:overlay val=\"{}\"/>{}{}</c:legend>",
            u8::from(ch.format.legend_overlay),
            surface_xml_at(&ch.format.legend, "c", "legend", &mut sink),
            text_txpr_at(ch.format.text.get("legend"), "c", "legend", &mut sink)
        );
    }
    s.push_str("<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart>");
    let mut chart_area = ch.format.chart_area.clone();
    chart_area.border_width = chart_area.border_width.or(ch.format.border_width);
    s.push_str(&surface_xml_at(&chart_area, "c", "chart_area", &mut sink));
    s.push_str(&text_txpr_at(ch.format.text.get("chart"), "c", "chart", &mut sink));
    s.push_str(&format_extension_classic(&stored_series_format(ch), "c", &mut sink));
    s.push_str("</c:chartSpace>");
    s
}

/// Whether a stored point label states anything the native `c:dLbl` writer cannot serialize, so
/// the extension must keep its block even while Data Labels is on (native XML cannot restore it).
fn point_label_has_extension_only(label: &gridcraft_model::ChartPointLabels) -> bool {
    label.text.name.is_some()
        || label.text.fill_choice.is_some()
        || label.position.as_deref().is_some_and(|position| label_position_to_xml(position).is_none())
}

/// Records each series' own colour beside a fill override, as the ChartEx writer does. On reopen
/// the native solid cannot be told apart from the series colour without this extension record.
fn stored_series_format(ch: &Chart) -> gridcraft_model::ChartFormat {
    let mut format = ch.format.clone();
    for (i, series) in ch.series.iter().enumerate() {
        if let Some(style) = format.series.get_mut(&i) {
            if style.fill_color.is_some() || style.gradient.is_some() || style.pattern.is_some() {
                // The record must name the colour the series has now: an override recorded before
                // the user chose another series colour would otherwise restore the old one (or
                // Automatic) on the next reopen. An opaque solid that already equals the series'
                // own colour is not an override, so no base record is kept for it.
                let base = series.color.unwrap_or_default();
                let redundant_solid = style.gradient.is_none()
                    && style.pattern.is_none()
                    && style.fill_color.is_some_and(|fill| fill[3] == 255 && base == gridcraft_model::Color::rgb(fill[0], fill[1], fill[2]));
                style.base_fill_color = (!redundant_solid).then_some(base);
            } else {
                // Nothing to tell apart from the series colour, so no record is kept: a later
                // native fill must not be mistaken for an override.
                style.base_fill_color = None;
            }
        }
        // Native `c:ser/c:dLbls` now carries the series' point overrides; don't keep a second
        // copy in the extension that would hide a later native edit. Deleted points keep their
        // stored formatting because native `c:dLbl` states only the delete; while Data Labels is
        // off, all point blocks stay stored because non-delete entries are suppressed natively.
        if let Some(style) = format.series.get_mut(&i) {
            if let Some(labels) = style.data_labels.as_mut() {
                if ch.data_labels {
                    // Non-deleted points stay stored only for properties the native point
                    // `c:dLbl` writer cannot serialize (a label typeface `name`); everything
                    // native XML can state is read back from it and may be edited there.
                    labels.points.retain(|_, label| label.delete || point_label_has_extension_only(label));
                    if style.data_labels_inherit && labels.points.is_empty() && labels == &gridcraft_model::ChartDataLabels::default() {
                        style.data_labels = None;
                        style.data_labels_inherit = false;
                    }
                }
            } else if style.data_labels_inherit {
                style.data_labels_inherit = false;
            }
        }
    }
    format
}

#[cfg(test)]
mod marker_safety_tests {
    use super::*;

    fn chart(kind: ChartKind) -> Chart {
        Chart {
            id: 1,
            kind,
            anchor: Default::default(),
            title: None,
            series: vec![Series { values: "{1,2,3}".into(), categories: Some("{1,2,3}".into()), ..Default::default() }; 3],
            legend: LegendPos::Bottom,
            data_labels: false,
            data_table: None,
            gridlines: true,
            style: 2,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            hole_size: 75,
            first_slice_angle: 0,
            format: Default::default(),
        }
    }

    #[test]
    fn group_point_labels_land_on_the_series_model_position() {
        // A single series with a non-zero native `c:idx` (a pivot-style chart) still takes model
        // position 0: the group's point deletion must reach it there, not under key 7.
        let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:ser><c:idx val="7"/><c:order val="0"/></c:ser><c:dLbls><c:dLbl><c:idx val="2"/><c:delete val="1"/></c:dLbl><c:showVal val="1"/><c:showCatName val="0"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showLegendKey val="0"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axPos val="b"/><c:scaling><c:min val="0"/><c:max val="1"/></c:scaling><c:axId val="1"/></c:catAx><c:valAx><c:axPos val="l"/><c:scaling><c:min val="0"/><c:max val="1"/></c:scaling><c:axId val="2"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#;
        let root = crate::xml::parse(xml.as_bytes()).unwrap();
        let (ch, _) = read_chart(&root).unwrap();
        let labels = ch.format.series.get(&0).and_then(|s| s.data_labels.as_ref()).expect("series 0 owns the group point");
        assert!(labels.points[&2].delete, "the group deletion reached model position 0");
        assert!(!ch.format.series.contains_key(&7), "nothing was keyed by the native idx");
    }

    #[test]
    fn choice_only_no_fill_exports_and_hidden_lines_keep_their_colour() {
        use gridcraft_model::{ChartSeriesFormat, ChartStroke, ChartTextFill, ChartTextFormat};
        let mut ch = chart(ChartKind::ColumnClustered);
        ch.title = Some("Sales".into());
        ch.data_labels = true;
        ch.format.text.insert("title".into(), ChartTextFormat { fill_choice: Some(ChartTextFill::None), ..Default::default() });
        ch.format.x_axis.line = ChartStroke { color: Some([255, 0, 0, 255]), width: Some(0.0) };
        ch.format.series.insert(
            0,
            ChartSeriesFormat {
                marker: Some("circle".into()),
                marker_no_fill: true,
                marker_border_color: Some([255, 255, 255, 255]),
                marker_border_width: Some(1.0),
                ..Default::default()
            },
        );
        let xml = write_chart(&Workbook::default(), 0, &ch, "Book");
        assert!(xml.contains("<a:defRPr><a:noFill/></a:defRPr>"), "a choice-only No Fill text role exports natively");
        let root = crate::xml::parse(xml.as_bytes()).unwrap();
        let back = read_chart(&root).unwrap().0;
        assert_eq!(back.format.x_axis.line.color, Some([255, 0, 0, 255]), "hiding an axis with noFill keeps its stored colour");
        assert_eq!(back.format.x_axis.line.width, Some(0.0));
        assert_eq!(
            back.format.series.get(&0).and_then(|s| s.marker_border_color),
            Some([255, 255, 255, 255]),
            "an explicit white marker border survives reopen"
        );
    }

    #[test]
    fn inline_picture_data_is_bounded_before_decoding() {
        assert_eq!(inline_picture_data_len(r#"{"chart_area":{"picture":{"data":"AQID","mime":"image/png"}}}"#), Some(3));
        assert_eq!(inline_picture_data_len(r#"{ "data" : "AQID" }"#), Some(3), "whitespace cannot hide an inline payload");
        assert_eq!(
            inline_picture_data_len(r#"{"chart_area":{"picture":{"d\u0061ta":"AQID"}}}"#),
            Some(3),
            "an escaped key cannot hide an inline payload"
        );
        assert_eq!(inline_picture_data_len(r#"{"chart_area":{"picture":{"data":"QQ=="}}}"#), Some(1), "base64 padding is not decoded bytes");
        assert_eq!(inline_picture_data_len(r#"{"chart_area":{"picture":{"data":"QQQ"}}}"#), Some(2), "unpadded 3 chars decode to 2 bytes");
        assert_eq!(inline_picture_data_len(r#"{"chart_area":{"picture":{"data":"QUJDRA"}}}"#), Some(4), "unpadded 6 chars decode to 4 bytes");
        assert_eq!(inline_picture_data_len(r#"{"chart_area":{"picture":{"data":"QUI="}}}"#), Some(2), "padding to a 4-char group keeps 2 bytes");
        assert_eq!(inline_picture_data_len(r#"{"chart_area":{"picture":{"data":"","mime":"image/png"}}}"#), Some(0));
        assert_eq!(inline_picture_data_len(r#"{"text":{"title":{"size":12.0}}}"#), Some(0));
        assert!(inline_picture_within(r#"{"chart_area":{"picture":{"data":"AQID"}}}"#, 3), "AQID decodes to 3 bytes");
        assert!(!inline_picture_within(r#"{"chart_area":{"picture":{"data":"AQID"}}}"#, 2), "an oversized inline payload is refused");
        assert!(inline_picture_within(r#"{"chart_area":{"picture":{"data":"QQ=="}}}"#, 1), "QQ== decodes to 1 byte");
        assert!(!inline_picture_within(r#"{"chart_area":{"picture":{"data":"QQ=="}}}"#, 0), "padding must not overcount");
        assert!(!inline_picture_within(r#"{"chart_area":{"picture":{"d\u0061ta":"AQID"}}}"#, 2), "escaped keys share the bound");
    }

    #[test]
    fn an_explicit_text_fill_choice_survives_a_reopen() {
        use gridcraft_model::{ChartPointLabels, ChartTextFill, ChartTextFormat};
        let mut ch = chart(ChartKind::ColumnClustered);
        ch.data_labels = true;
        ch.format.text.insert("title".into(), ChartTextFormat { fill_choice: Some(ChartTextFill::None), ..Default::default() });
        let labels = ch.format.series.entry(0).or_default().data_labels.get_or_insert_with(Default::default);
        labels.text.color = Some([10, 20, 30, 255]);
        labels.text.fill_choice = Some(ChartTextFill::Solid);
        labels.points.insert(
            1,
            ChartPointLabels {
                text: ChartTextFormat { color: Some([1, 2, 3, 255]), fill_choice: Some(ChartTextFill::Solid), ..Default::default() },
                ..Default::default()
            },
        );
        let xml = write_chart(&Workbook::default(), 0, &ch, "Book");
        let root = crate::xml::parse(xml.as_bytes()).unwrap();
        let back = read_chart(&root).unwrap().0;
        assert_eq!(
            back.format.text.get("title").and_then(|t| t.fill_choice),
            Some(ChartTextFill::None),
            "a role carrying only fill_choice is retained"
        );
        let kept = back.format.series.get(&0).and_then(|s| s.data_labels.as_ref()).expect("series label block");
        assert_eq!(kept.text.fill_choice, Some(ChartTextFill::Solid));
        assert_eq!(
            kept.points.get(&1).and_then(|p| p.text.fill_choice),
            Some(ChartTextFill::Solid),
            "a point's explicit choice stays in the extension"
        );
    }

    #[test]
    fn a_marker_border_nofill_hides_a_positive_native_width() {
        let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:lineChart><c:ser><c:idx val="0"/><c:order val="0"/><c:marker><c:symbol val="circle"/><c:spPr><a:ln w="25400"><a:noFill/></a:ln></c:spPr></c:marker></c:ser><c:axId val="1"/><c:axId val="2"/></c:lineChart><c:catAx><c:axPos val="b"/><c:scaling><c:min val="0"/><c:max val="1"/></c:scaling><c:axId val="1"/></c:catAx><c:valAx><c:axPos val="l"/><c:scaling><c:min val="0"/><c:max val="1"/></c:scaling><c:axId val="2"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#;
        let root = crate::xml::parse(xml.as_bytes()).unwrap();
        let (ch, _) = read_chart(&root).unwrap();
        assert_eq!(ch.format.series.get(&0).and_then(|s| s.marker_border_width), Some(0.0), "noFill wins over the 2pt w");
    }

    #[test]
    fn mixed_scatter_line_override_preserves_unstyled_and_marker_styled_siblings() {
        for color in [None, Color::from_hex("#123456")] {
            let mut ch = chart(ChartKind::Scatter);
            for series in &mut ch.series {
                series.color = color;
            }
            ch.format.series.insert(0, gridcraft_model::ChartSeriesFormat { line_width: Some(2.0), ..Default::default() });
            ch.format.series.insert(2, gridcraft_model::ChartSeriesFormat { marker_size: Some(9.0), ..Default::default() });
            for _ in 0..3 {
                let xml = write_chart(&Workbook::default(), 0, &ch, "Book");
                let root = crate::xml::parse(xml.as_bytes()).unwrap();
                let group = root.path(&["chart", "plotArea", "scatterChart"]).unwrap();
                let series: Vec<_> = group.kids("ser").collect();
                assert!(series[0].path(&["spPr", "ln", "solidFill"]).is_some());
                for ser in &series[1..] {
                    assert!(ser.path(&["spPr", "ln", "noFill"]).is_some());
                    assert_eq!(ser.path(&["marker", "symbol"]).and_then(|m| m.attr("val")), Some("circle"));
                }
                ch = read_chart(&root).unwrap().0;
                assert_eq!(ch.format.series[&0].line_width, Some(2.0));
                for i in [1, 2] {
                    assert!(ch.format.series[&i].no_line);
                    assert_eq!(ch.format.series[&i].marker.as_deref(), Some("circle"));
                }
            }
        }
    }

    #[test]
    fn marker_only_first_scatter_keeps_a_line_series_explicit_circle() {
        let mut ch = chart(ChartKind::Scatter);
        ch.format.series.insert(0, gridcraft_model::ChartSeriesFormat { no_line: true, marker: Some("circle".into()), ..Default::default() });
        ch.format.series.insert(1, gridcraft_model::ChartSeriesFormat { line_width: Some(2.0), marker: Some("circle".into()), ..Default::default() });

        let xml = write_chart(&Workbook::default(), 0, &ch, "Book");
        let root = crate::xml::parse(xml.as_bytes()).unwrap();
        let group = root.path(&["chart", "plotArea", "scatterChart"]).unwrap();
        let series: Vec<_> = group.kids("ser").collect();
        assert!(series[0].path(&["spPr", "ln", "noFill"]).is_some());
        assert_eq!(series[0].path(&["marker", "symbol"]).and_then(|m| m.attr("val")), Some("circle"));
        assert!(series[1].path(&["spPr", "ln", "solidFill"]).is_some());
        assert_eq!(series[1].path(&["marker", "symbol"]).and_then(|m| m.attr("val")), Some("circle"));

        let back = read_chart(&root).unwrap().0;
        assert_eq!(back.format.series[&1].line_width, Some(2.0));
        assert_eq!(back.format.series[&1].marker.as_deref(), Some("circle"));
    }

    #[test]
    fn horizontal_bar_native_gridline_strokes_follow_visual_orientation() {
        for kind in [ChartKind::BarClustered, ChartKind::ColumnClustered, ChartKind::Scatter] {
            let mut ch = chart(kind);
            ch.format.vertical_gridlines = true;
            ch.format.vertical_gridline = gridcraft_model::ChartStroke { color: Some([255, 0, 0, 255]), width: Some(2.0) };
            ch.format.horizontal_gridline = gridcraft_model::ChartStroke { color: Some([0, 0, 255, 255]), width: Some(3.0) };
            let xml = write_chart(&Workbook::default(), 0, &ch, "Book");
            let root = crate::xml::parse(xml.as_bytes()).unwrap();
            let plot = root.path(&["chart", "plotArea"]).unwrap();
            for axis in plot.children.iter().filter(|a| matches!(a.name.as_str(), "catAx" | "valAx")) {
                let grid = axis.child("majorGridlines").unwrap();
                let surface = read_surface(grid.child("spPr"), &Theme::default());
                let expected =
                    if matches!(axis.child_val("axPos"), Some("b" | "t")) { &ch.format.vertical_gridline } else { &ch.format.horizontal_gridline };
                assert_eq!(surface.border, expected.color, "{kind:?}");
                assert_eq!(surface.border_width, expected.width, "{kind:?}");
            }
            // Import native XML alone so an extension cannot mask a swapped style.
            let native = xml.split("<c:extLst>").next().unwrap().to_owned() + "</c:chartSpace>";
            let root = crate::xml::parse(native.as_bytes()).unwrap();
            let back = read_chart(&root).unwrap().0;
            assert_eq!(back.format.vertical_gridline, ch.format.vertical_gridline);
            assert_eq!(back.format.horizontal_gridline, ch.format.horizontal_gridline);
        }
    }

    #[test]
    fn custom_extension_marker_is_restricted_to_supported_xml_tokens() {
        let series = Series { values: "A1:A2".into(), ..Default::default() };
        let format = gridcraft_model::ChartSeriesFormat { marker: Some("circle\"/><c:evil/>".into()), ..Default::default() };
        let xml = series_xml(
            &series,
            0,
            G::Line { grouping: "standard", markers: true },
            SeriesStyle { own: ChartKind::LineMarkers, wb: &Workbook::default(), si: 0, spec: Some(&format), stock_close: false, show_labels: true },
            &mut NoPicture,
        );
        assert!(xml.contains("<c:symbol val=\"circle\"/>"));
        assert!(!xml.contains("<c:evil/>"));
    }

    #[test]
    fn native_xlsx_format_overrides_extension_but_extension_keeps_gridcraft_only_fields() {
        let custom = gridcraft_model::ChartFormat {
            x_axis: gridcraft_model::ChartAxis { minimum: Some(5.0), maximum: Some(50.0), ..Default::default() },
            legend_overlay: true,
            text: [("title".into(), gridcraft_model::ChartTextFormat { size: Some(22.0), ..Default::default() })].into_iter().collect(),
            series: [(0, gridcraft_model::ChartSeriesFormat { marker: Some("circle".into()), smooth: Some(false), ..Default::default() })]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let ext = format_extension(&custom, "c");
        let xml = format!(
            r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>Chart</a:t></a:r></a:p></c:rich></c:tx></c:title><c:legend><c:legendPos val="b"/><c:overlay val="0"/></c:legend><c:plotArea><c:lineChart><c:ser><c:idx val="0"/><c:order val="0"/><c:spPr><a:ln w="25400"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:ln></c:spPr><c:marker><c:symbol val="none"/></c:marker><c:smooth val="1"/></c:ser><c:axId val="1"/><c:axId val="2"/></c:lineChart><c:catAx><c:axPos val="b"/><c:scaling><c:min val="0"/><c:max val="75"/></c:scaling></c:catAx><c:valAx><c:axPos val="l"/><c:scaling><c:min val="0"/><c:max val="100"/></c:scaling></c:valAx></c:plotArea></c:chart>{ext}</c:chartSpace>"#
        );
        let root = crate::xml::parse(xml.as_bytes()).unwrap();
        let chart = read_chart(&root).unwrap().0;
        assert_eq!(chart.format.x_axis.minimum, Some(0.0));
        assert_eq!(chart.format.x_axis.maximum, Some(75.0));
        assert_eq!(chart.format.y_axis.maximum, Some(100.0));
        assert!(!chart.format.legend_overlay);
        assert_eq!(chart.format.text["title"].size, Some(22.0));
        assert_eq!(chart.format.series[&0].marker, None);
        assert_eq!(chart.format.series[&0].smooth, Some(true));
        assert_eq!(chart.format.series[&0].line_width, Some(2.0));
    }
}
