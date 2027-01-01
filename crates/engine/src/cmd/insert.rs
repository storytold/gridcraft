//! Insert tab: tables, charts, sparklines, pictures, shapes, hyperlinks, comments and notes,
//! conditional formatting (Home › Styles) and symbols.

use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, RangeRef};
use gridcraft_formula::adjust::{Axis, Edit};
use gridcraft_model::{
    Anchor, BorderLine, BorderStyle, Borders, Cell, CellPicture, CfOperator, CfRule, CfValueKind, Chart, ChartKind, Color, Comment, CondFormat, Fill,
    Formula, Hyperlink, Image, LegendPos, ObjKind, ObjRef, Series, Shape, ShapeKind, Sheet, Sparkline, SparklineKind, Style, Table, TableColumn,
    TotalsFn, Underline, Workbook, preset_from_xml_name,
};
use serde_json::{Value as Json, json};

use super::sheet::{rewrite, shift_cell_features};
use super::{
    CommandSpec, EngineError, PROTECTED, Result, Session, anchor_mode_name, anchor_mode_param, bad, bool_param, cell_param, cell_param_on, cmd, edit,
    f64_param, has_doc, locked_cell_error, ok, split_sheet, str_param, target_range, target_ranges, target_sheet, u32_param,
};
use crate::selection::current_region;
mod chart;
mod cond_format;
mod links;
mod objects;
mod table;

use gridcraft_model::ChartFormat;

pub(super) use chart::update_data_table;
pub use chart::{build_chart, chart_kind, recommend_charts, scatter_x_from_first, series_from_range};
use chart::{chart_delete, chart_set, chart_switch, insert_chart};
use cond_format::{add_cf, clear_cf, insert_icon, manage_cf};
use links::{comment, delete_comment, insert_link, open_link, reply_comment, resolve_comment, show_note};
use objects::{delete_object, insert_picture, insert_shape, insert_sparkline, move_object, set_anchor_mode, shape_set_text};
use table::{format_as_table, insert_table, table_convert, table_flag, table_rename, table_style, table_total_fn};
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "insert.table",
            "Table",
            ["Insert", "Tables"],
            Some("Cmd+T"),
            "{range?, header?: true, style?: \"TableStyleMedium2\", name?}",
            has_doc,
            insert_table
        ),
        cmd!(
            "home.formatAsTable",
            "Format as Table",
            ["Home", "Styles"],
            None,
            "{range?, style: \"TableStyleMedium2\", header?} (inside a table: restyles it)",
            has_doc,
            format_as_table
        ),
        cmd!("table.totalRow", "Total Row", ["Table", "Table Style Options"], None, "{table?, on?: bool}", has_doc, |s, p| table_flag(
            s, p, "totals"
        )),
        cmd!("table.bandedRows", "Banded Rows", ["Table", "Table Style Options"], None, "{table?, on?}", has_doc, |s, p| table_flag(
            s,
            p,
            "bandedRows"
        )),
        cmd!("table.bandedColumns", "Banded Columns", ["Table", "Table Style Options"], None, "{table?, on?}", has_doc, |s, p| table_flag(
            s,
            p,
            "bandedCols"
        )),
        cmd!("table.headerRow", "Header Row", ["Table", "Table Style Options"], None, "{table?, on?}", has_doc, |s, p| table_flag(s, p, "header")),
        cmd!("table.firstColumn", "First Column", ["Table", "Table Style Options"], None, "{table?, on?}", has_doc, |s, p| table_flag(
            s, p, "firstCol"
        )),
        cmd!("table.lastColumn", "Last Column", ["Table", "Table Style Options"], None, "{table?, on?}", has_doc, |s, p| table_flag(s, p, "lastCol")),
        cmd!("table.style", "Table Styles", ["Table", "Table Styles"], None, "{table?, style}", has_doc, table_style),
        cmd!("table.rename", "Table Name", ["Table", "Properties"], None, "{table?, name}", has_doc, table_rename),
        cmd!("table.convertToRange", "Convert to Range", ["Table", "Tools"], None, "{table?}", has_doc, table_convert),
        cmd!(
            "table.totalFunction",
            "Totals Function",
            [],
            None,
            "{table?, column: \"Sales\", function: sum|average|count|countNums|max|min|stdDev|var|none}",
            has_doc,
            table_total_fn
        ),
        cmd!(
            "insert.chart",
            "Insert Chart",
            ["Insert", "Charts"],
            None,
            "{range?, type?: column|bar|line|pie|doughnut|area|scatter|bubble|radar|combo|histogram|pareto|waterfall|funnel|treemap|sunburst|boxWhisker|stock, subtype?: clustered|stacked|stacked100|markers|stacked100Markers, title?, at?: \"H2\", width?, height?, format?: ChartFormat (validated before insertion), style?: 1..16 (clamped, default 2), legend?: none|bottom|top|left|right (default right for pie/doughnut, bottom otherwise; unknown strings use bottom), dataLabels?: false, gridlines?: bool (default depends on chart type)} → {chart}: appearance is part of the single undoable, journaled insertion",
            has_doc,
            insert_chart
        ),
        cmd!(
            "insert.recommendedCharts",
            "Recommended Charts",
            ["Insert", "Charts"],
            None,
            "{range?, type?, subtype?} (no type: the first of insert.chartRecommendations; the ribbon button opens the dialog)",
            has_doc,
            |s, p| insert_chart(s, &if p.get("type").is_some() { p.clone() } else { with(p, "type", json!("auto")) })
        ),
        cmd!(
            query "insert.chartRecommendations",
            "Chart Recommendations",
            [],
            None,
            "{range?} → [{type, subtype, label}] chart types that suit the data's shape, best first",
            has_doc,
            |s, p| Ok(Json::Array(recommend_charts(s, p)?.into_iter().map(|(t, sub, label)| json!({"type": t, "subtype": sub, "label": label})).collect()))
        ),
        cmd!(
            "chart.set",
            "Chart Properties",
            ["Chart Design"],
            None,
            "{chart?: id, type?, subtype?: clustered|stacked|stacked100|markers|stacked100Markers, title?, legend?: none|bottom|top|left|right, dataLabels?, gridlines?, dataTable?: bool, dataTableKeys?: bool, dataTableHorizontalBorder?: bool, dataTableVerticalBorder?: bool, dataTableOutline?: bool (data tables: column/bar/line/area and compatible combo charts), quartiles?: exclusive|inclusive, style?, holeSize?, firstSliceAngle?, xTitle?, yTitle?, at?, width?, height?, dx?, dy?, format?: ChartFormat replacement value for all stored chart-format settings}",
            has_doc,
            chart_set
        ),
        cmd!("chart.switchRowColumn", "Switch Row/Column", ["Chart Design", "Data"], None, "{chart?}", has_doc, chart_switch),
        cmd!("chart.delete", "Delete Chart", [], None, "{chart?}", has_doc, chart_delete),
        cmd!(
            "insert.sparkline",
            "Sparklines",
            ["Insert", "Sparklines"],
            None,
            "{range: \"B2:M2\", location: \"N2\", type?: line|column|winLoss, markers?}",
            has_doc,
            insert_sparkline
        ),
        cmd!(
            "insert.picture",
            "Picture",
            ["Insert", "Illustrations"],
            None,
            "{path? | base64?: \"...\", mime?, at?: \"B2\", width?, height?, alt?, mode?: moveOnly|moveAndSize|absolute, placement?: cell|overCells}",
            has_doc,
            insert_picture
        ),
        cmd!(
            "insert.shape",
            "Shapes",
            ["Insert", "Illustrations"],
            None,
            "{kind: rectangle|roundedRectangle|ellipse|triangle|line|arrow|textBox, preset?: <ECMA-376 preset name, e.g. roundRect|star5|flowChartDecision>, at?, dx?, dy?, width?, height?, text?, fill?, line?}",
            has_doc,
            insert_shape
        ),
        cmd!(
            "insert.icons",
            "Icons",
            ["Insert", "Illustrations"],
            None,
            "{name: chart|table|sum|filter|lock|comment|picture|book|folder|search|calc|check|… , at?, size?: 48, color?: hex}",
            has_doc,
            insert_icon
        ),
        cmd!("insert.textBox", "Text Box", ["Insert", "Text"], None, "{at?, width?, height?, text?}", has_doc, |s, p| insert_shape(
            s,
            &with(p, "kind", json!("textBox"))
        )),
        cmd!("shape.setText", "Edit Text Box", [], None, "{id: textBox id, text: string}", has_doc, shape_set_text),
        cmd!("object.delete", "Delete Object", [], None, "{kind: chart|image|shape|slicer|equation|control, id}", has_doc, delete_object),
        cmd!(
            "object.move",
            "Move Object",
            [],
            None,
            "{kind: chart|image|shape|slicer|equation|control, id, at?: \"C3\", dx?, dy?, width?, height? (each at most 10,000 points, or the object's current size when a file made it larger), rotation?: degrees clockwise (shapes, not ink)}",
            has_doc,
            move_object
        ),
        cmd!(
            "object.setAnchorMode",
            "Object Properties",
            [],
            None,
            "{kind: chart|image|shape|slicer|equation|control, id, mode: moveAndSize|moveOnly|absolute}",
            has_doc,
            set_anchor_mode
        ),
        cmd!(
            "insert.link",
            "Link",
            ["Insert", "Links"],
            Some("Cmd+K"),
            "{cell?, target: \"https://…\" | \"Book.xlsx\" | \"Sheet2!A1\" | \"mailto:…\", text?, tooltip?, remove?: bool}",
            has_doc,
            insert_link
        ),
        cmd!(
            "link.open",
            "Open Hyperlink",
            [],
            None,
            "{url?: \"https://…\" | \"mailto:…\" | \"Sheet2!A1\", cell?} (default: the cell's link); a reference selects; a web or e-mail address is an error unless the host allows it: the user opens those by clicking the link and confirming; any scheme but http, https and mailto is always an error",
            has_doc,
            open_link
        ),
        cmd!("review.newNote", "New Note", ["Review", "Notes"], Some("Shift+F2"), "{cell?, text, author?}", has_doc, |s, p| comment(s, p, false)),
        cmd!("review.newComment", "New Comment", ["Review", "Comments"], Some("Cmd+Shift+F2"), "{cell?, text, author?}", has_doc, |s, p| comment(
            s, p, true
        )),
        cmd!("review.replyComment", "Reply", [], None, "{cell?, text, author?}", has_doc, reply_comment),
        cmd!("review.resolveComment", "Resolve Thread", [], None, "{cell?, resolved?: true}", has_doc, resolve_comment),
        cmd!("review.deleteComment", "Delete Comment", ["Review", "Comments"], None, "{cell?}", has_doc, delete_comment),
        cmd!("review.showNote", "Show/Hide Note", ["Review", "Notes"], None, "{cell?}", has_doc, show_note),
        cmd!(
            "insert.symbol",
            "Symbol",
            ["Insert", "Symbols"],
            None,
            "{char: \"€\"} (inserted at the end of the active cell's text)",
            has_doc,
            insert_symbol
        ),
        cmd!(
            "home.conditionalFormat",
            "Conditional Formatting",
            ["Home", "Styles"],
            None,
            "{range?, rule: {type: cellIs|expression|containsText|beginsWith|endsWith|blanks|noBlanks|errors|noErrors|duplicate|unique|top10|aboveAverage|timePeriod|colorScale|dataBar|iconSet, operator?, value?, value2?, formula?, text?, rank?, bottom?, percent?, below?, period?, colors?: [..], stops?: [{type: min|max|num|percent|percentile|formula, value?, color}], color?, set?, style?: {font?: {bold?, italic?, color?}, fill?: \"#FFC7CE\" | {pattern?, fg?, bg?}, borders?, num_fmt?} (colours \"#RRGGBB\") | preset?: lightRedFill|redText|yellowFill|greenFill|redBorder|lightRedFillDarkRedText…}; a text `value` is matched as text, or kept when already a quoted literal}",
            has_doc,
            add_cf
        ),
        cmd!("home.clearRules", "Clear Rules", ["Home", "Styles", "Conditional Formatting"], None, "{range?|sheet: true}", has_doc, clear_cf),
        cmd!(
            "home.manageRules",
            "Manage Rules…",
            ["Home", "Styles", "Conditional Formatting"],
            None,
            "{delete?: index, moveUp?: index, moveDown?: index, edit?: index, rule?: {...} (with edit)}",
            has_doc,
            manage_cf
        ),
    ]
}

fn with(p: &Json, k: &str, v: Json) -> Json {
    let mut m = p.as_object().cloned().unwrap_or_default();
    m.insert(k.into(), v);
    Json::Object(m)
}

fn block(s: &Session, p: &Json) -> Result<RangeRef> {
    if p.get("range").is_some() {
        return target_range(s, p);
    }
    let d = s.doc()?;
    let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
    let sel = d.selection.current();
    if !sel.is_single() {
        return Ok(sel);
    }
    Ok(current_region(sh, d.selection.active))
}

/// Rejects invalid formatting before a command mutates chart state or consumes undo history.
/// Bounds on optional values and collection sizes also protect rendering and serialized output.
fn validate_chart_format(cmd: &str, f: &mut ChartFormat, existing: Option<&ChartFormat>) -> Result<()> {
    // The XLSX reader keeps frame alt text up to file limits rather than these command limits, so
    // an unchanged imported value stays editable; a new or changed over-limit value is rejected.
    let alt_text_ok = |value: &Option<String>, stored: Option<&str>, limit: usize| {
        value.as_deref().is_none_or(|text| text.chars().count() <= limit || stored == Some(text))
    };
    if !alt_text_ok(&f.alt_title, existing.and_then(|e| e.alt_title.as_deref()), 255)
        || !alt_text_ok(&f.alt_description, existing.and_then(|e| e.alt_description.as_deref()), 32_767)
    {
        return Err(bad(cmd, "Alt text title is limited to 255 characters and description to 32767."));
    }
    // A decorative object is described by its surroundings, not its alt text: Excel keeps no
    // description for one, so setting the flag drops any description the same call carried.
    if f.alt_decorative {
        f.alt_description = None;
    }
    // Effect lengths are non-negative finite points (blur, shadow blur/distance, glow and soft-edge
    // radius, reflection blur/distance) or percentages (reflection positions and sizes): the
    // renderer ignores invalid lengths and the XLSX writer omits them, so reject them here instead
    // of storing effects that render and reopen differently. Reflection alpha endpoints are
    // percentages (0–100), as the renderer and XLSX writer both assume.
    fn length_ok(value: Option<f32>) -> bool {
        value.is_none_or(|value| value.is_finite() && value >= 0.0)
    }
    fn radius_ok(value: f32) -> bool {
        value.is_finite() && value >= 0.0
    }
    // The renderer paints a reflection at 100% at most while XLSX import keeps a larger imported
    // value unchanged: a new or changed size must be in the rendered 0–100% range, and an
    // unchanged imported value above it stays editable. `stored` is that value before this edit.
    fn reflection_size_ok(value: Option<f32>, stored: Option<f32>) -> bool {
        value.is_none_or(|value| value.is_finite() && ((0.0..=100.0).contains(&value) || stored == Some(value)))
    }
    fn effects_ok(effects: &gridcraft_model::ChartEffects, existing: Option<&gridcraft_model::ChartEffects>) -> bool {
        let shadow_ok = |shadow: &gridcraft_model::ChartShadow| {
            length_ok(shadow.blur) && length_ok(shadow.distance) && shadow.alpha.is_none_or(|alpha| alpha <= 100)
        };
        let reflection_ok = |reflection: &gridcraft_model::ChartReflection| {
            let stored = existing.and_then(|e| e.reflection.as_ref());
            length_ok(reflection.blur)
                && length_ok(reflection.distance)
                && reflection.start_pos.is_none_or(|pos| (0.0..=100.0).contains(&pos))
                && reflection.end_pos.is_none_or(|pos| (0.0..=100.0).contains(&pos))
                && reflection_size_ok(reflection.size_x, stored.and_then(|r| r.size_x))
                && reflection_size_ok(reflection.size_y, stored.and_then(|r| r.size_y))
                && reflection.start_alpha.is_none_or(|alpha| alpha <= 100)
                && reflection.end_alpha.is_none_or(|alpha| alpha <= 100)
        };
        effects.blur.as_ref().is_none_or(|blur| radius_ok(blur.radius))
            && effects.outer_shadow.as_ref().is_none_or(shadow_ok)
            && effects.inner_shadow.as_ref().is_none_or(shadow_ok)
            && effects.glow.as_ref().is_none_or(|glow| length_ok(glow.radius) && glow.alpha.is_none_or(|alpha| alpha <= 100))
            && effects.soft_edge.as_ref().is_none_or(|edge| radius_ok(edge.radius))
            && effects.reflection.as_ref().is_none_or(reflection_ok)
    }
    let surface_effects = |surface: &gridcraft_model::ChartSurface, existing: Option<&gridcraft_model::ChartSurface>| {
        effects_ok(&surface.effects, existing.map(|surface| &surface.effects))
    };
    let text_effects = |text: &gridcraft_model::ChartTextFormat, existing: Option<&gridcraft_model::ChartTextFormat>| {
        effects_ok(&text.effects, existing.map(|text| &text.effects))
    };
    let label_effects_ok = f.data_label_options.as_ref().is_none_or(|options| {
        let before = existing.and_then(|e| e.data_label_options.as_ref());
        surface_effects(&options.fill, before.map(|o| &o.fill))
            && text_effects(&options.text, before.map(|o| &o.text))
            && options.points.iter().all(|(index, point)| {
                let before = before.and_then(|o| o.points.get(index));
                surface_effects(&point.fill, before.map(|p| &p.fill)) && text_effects(&point.text, before.map(|p| &p.text))
            })
    });
    let series_effects_ok = f.series.iter().all(|(index, style)| {
        let before = existing.and_then(|e| e.series.get(index));
        effects_ok(&style.effects, before.map(|style| &style.effects))
            && style.label_points.iter().all(|(point_index, label)| {
                let before = before.and_then(|style| style.label_points.get(point_index));
                surface_effects(&label.fill, before.map(|label| &label.fill)) && text_effects(&label.text, before.map(|label| &label.text))
            })
    });
    if !surface_effects(&f.chart_area, existing.map(|e| &e.chart_area))
        || !surface_effects(&f.plot_area, existing.map(|e| &e.plot_area))
        || !surface_effects(&f.legend, existing.map(|e| &e.legend))
        || f.text.iter().any(|(role, text)| !text_effects(text, existing.and_then(|e| e.text.get(role))))
        || !label_effects_ok
        || !series_effects_ok
    {
        return Err(bad(
            cmd,
            "Effect lengths must be finite and non-negative; shadow, glow and reflection alpha must be between 0 and 100; reflection positions and sizes must be between 0 and 100",
        ));
    }
    // One opacity source per gradient stop: fold a stop's colour alpha into its percent alpha so
    // the renderer, the format pane and the XLSX writer agree.
    f.normalize_gradient_opacity();
    if [f.legend_position, f.trendline_label_position].into_iter().flatten().flatten().any(|n| !n.is_finite() || !(0.0..=1.0).contains(&n)) {
        return Err(bad(cmd, "Chart annotation positions must be between 0 and 1"));
    }
    let text_ok = |t: &gridcraft_model::ChartTextFormat| {
        !t.size.is_some_and(|n| !n.is_finite() || !(1.0..=144.0).contains(&n)) && !t.name.as_ref().is_some_and(|n| n.len() > 256)
    };
    let labels_ok =
        f.data_label_options.as_ref().is_none_or(|options| text_ok(&options.text) && options.points.values().all(|point| text_ok(&point.text)));
    let series_labels_ok = f.series.values().all(|series| {
        series
            .label_points
            .values()
            .all(|point| text_ok(&point.text) && point.number_format.as_ref().is_none_or(|format| !format.is_empty() && format.len() <= 256))
    });
    if f.text.len() > 16
        || f.text.iter().any(|(role, t)| {
            !matches!(
                role.as_str(),
                "chart" | "title" | "legend" | "x_axis" | "y_axis" | "x_axis_title" | "y_axis_title" | "data_labels" | "trendline"
            ) || !text_ok(t)
        })
        || !labels_ok
        || !series_labels_ok
    {
        return Err(bad(cmd, "Invalid chart text format"));
    }
    for a in [&f.x_axis, &f.y_axis] {
        if a.minimum.is_some_and(|v| !v.is_finite() || v.abs() > 1e100 || (a.logarithmic && v <= 0.0))
            || a.maximum.is_some_and(|v| !v.is_finite() || v.abs() > 1e100 || (a.logarithmic && v <= 0.0))
            || a.minimum.zip(a.maximum).is_some_and(|(lo, hi)| hi <= lo)
            || a.major_unit.is_some_and(|v| !v.is_finite() || v <= 0.0 || v > 1e100)
            || a.number_format.as_ref().is_some_and(|v| v.len() > 256)
            || a.major_tick.as_deref().is_some_and(|v| !matches!(v, "none" | "in" | "out" | "cross"))
            || a.minor_tick.as_deref().is_some_and(|v| !matches!(v, "none" | "in" | "out" | "cross"))
            || a.minor_unit.is_some_and(|v| !v.is_finite() || v <= 0.0 || v > 1e100)
            || a.display_unit.is_some_and(|v| !v.is_finite() || v <= 0.0 || v > 1e100)
        {
            return Err(bad(cmd, "Axis bounds must increase; logarithmic bounds and major units must be positive."));
        }
    }
    let width_ok = |v: Option<f32>| v.is_none_or(|v| v.is_finite() && (0.0..=20.0).contains(&v));
    if [&f.x_axis.line, &f.y_axis.line, &f.x_axis.tick_line, &f.y_axis.tick_line, &f.horizontal_gridline, &f.vertical_gridline]
        .iter()
        .any(|v| !width_ok(v.width))
    {
        return Err(bad(cmd, "Invalid axis/grid line width"));
    }
    if !width_ok(f.border_width)
        || !width_ok(f.legend.border_width)
        || f.data_label_options
            .as_ref()
            .is_some_and(|options| !width_ok(options.fill.border_width) || options.points.values().any(|point| !width_ok(point.fill.border_width)))
        || f.series.values().any(|style| style.label_points.values().any(|point| !width_ok(point.fill.border_width)))
        || [&f.chart_area, &f.plot_area].iter().any(|s| !width_ok(s.border_width))
        || f.gap_width.is_some_and(|n| !n.is_finite() || !(0.0..=500.0).contains(&n))
        || f.overlap.is_some_and(|n| !n.is_finite() || !(-100.0..=100.0).contains(&n))
        // The XLSX sanitizer retains series indices 0..255 (256 stored formats); the renderer
        // draws at most 255. Keep all 256 addressable so an imported format remains editable.
        || f.series.len() > 256
        || f.series.values().any(|v| {
            !width_ok(v.line_width)
                || !width_ok(v.border_width)
                || !width_ok(v.marker_border_width)
                || v.marker_size.is_some_and(|n| !n.is_finite() || !(2.0..=72.0).contains(&n))
                || v.marker
                    .as_deref()
                    .is_some_and(|m| !matches!(m, "none" | "circle" | "square" | "diamond" | "triangle" | "cross" | "plus" | "star" | "dash"))
        })
    {
        return Err(bad(cmd, "Invalid line width, marker size or marker type."));
    }
    // A picture must decode before it replaces the current fill: the fill has priority over the
    // gradient and solid colours at paint and PDF export, so a signature-only or truncated file
    // would leave the element with no fill at all. Pictures already stored on the chart are
    // retained unchanged so unrelated edits (font, title, ...) stay possible.
    validate_chart_pictures(cmd, f, existing)
}

fn validate_chart_pictures(cmd: &str, f: &ChartFormat, existing: Option<&ChartFormat>) -> Result<()> {
    // The retained pictures are indexed by their content so an unrelated edit never compares every
    // payload with every stored picture; the bucket keeps the full picture equality.
    let mut retained: std::collections::HashMap<u64, Vec<&gridcraft_model::ChartPictureFill>> = std::collections::HashMap::new();
    for picture in existing.map(format_pictures).into_iter().flatten() {
        retained.entry(picture_key(picture)).or_default().push(picture);
    }
    let mut seen_pictures: std::collections::HashMap<u64, Vec<&gridcraft_model::ChartPictureFill>> = std::collections::HashMap::new();
    for picture in format_pictures(f) {
        let key = picture_key(picture);
        let seen = seen_pictures.entry(key).or_default();
        // Full picture equality, not just the content key: the same bytes with another crop or
        // tiling are a distinct picture and must still be validated.
        if seen.contains(&picture) {
            continue;
        }
        seen.push(picture);
        let unchanged = retained.get(&key).is_some_and(|bucket| bucket.contains(&picture));
        if !unchanged {
            validate_picture(cmd, picture)?;
        }
    }
    Ok(())
}

/// A content hash of one picture fill: the MIME type, the opacity and the encoded bytes.
fn picture_key(picture: &gridcraft_model::ChartPictureFill) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    picture.mime.hash(&mut hasher);
    picture.alpha.hash(&mut hasher);
    picture.data.len().hash(&mut hasher);
    picture.data.hash(&mut hasher);
    hasher.finish()
}

/// Every picture fill a format stores, wherever it hides: role texts, the legend and area
/// surfaces, data-label options (including per-point labels) and series fills.
fn format_pictures(f: &ChartFormat) -> impl Iterator<Item = &gridcraft_model::ChartPictureFill> {
    let options = f.data_label_options.iter().flat_map(|o| {
        o.points
            .values()
            .flat_map(|p| p.fill.picture.as_ref().into_iter().chain(p.text.picture.as_ref()))
            .chain(o.fill.picture.as_ref())
            .chain(o.text.picture.as_ref())
    });
    let series_labels = f
        .series
        .values()
        .flat_map(|style| style.label_points.values().flat_map(|point| point.fill.picture.as_ref().into_iter().chain(point.text.picture.as_ref())));
    f.text
        .values()
        .filter_map(|t| t.picture.as_ref())
        .chain(f.legend.picture.as_ref().into_iter().chain(f.chart_area.picture.as_ref()).chain(f.plot_area.picture.as_ref()))
        .chain(f.series.values().filter_map(|s| s.picture.as_ref()))
        .chain(series_labels)
        .chain(options)
}

/// Decode-validates one picture fill, the way `insert.picture` does: a signature alone does not
/// prove the pixels decode. Vector-only EMF/WMF has no raster decode to prove and passes on the
/// model's own `sanitized` rule.
fn validate_picture(cmd: &str, picture: &gridcraft_model::ChartPictureFill) -> Result<()> {
    if picture.data.len() as u64 > gridcraft_model::MAX_CHART_PICTURE_BYTES {
        return Err(bad(cmd, "The picture is larger than the 64 MiB XLSX chart media limit; the current fill was kept"));
    }
    let picture =
        picture.clone().sanitized().ok_or_else(|| bad(cmd, "The picture is not a supported PNG, JPEG, GIF, BMP, TIFF, EMF or WMF image"))?;
    let Some(format) = image::ImageFormat::from_mime_type(&picture.mime) else { return Ok(()) };
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(picture.data.as_slice()), format);
    let limits = || {
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(gridcraft_chart::MAX_PICTURE_SIDE);
        limits.max_image_height = Some(gridcraft_chart::MAX_PICTURE_SIDE);
        limits.max_alloc = Some(gridcraft_chart::MAX_PICTURE_DECODE_BYTES);
        limits
    };
    reader.limits(limits());
    let (w, h) = reader.into_dimensions().map_err(|_| bad(cmd, "The picture's pixels do not decode; the current fill was kept"))?;
    if u64::from(w) * u64::from(h) > gridcraft_chart::MAX_PICTURE_PIXELS {
        return Err(bad(cmd, "The picture has more pixels than a chart can render; the current fill was kept"));
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(picture.data.as_slice()), format);
    reader.limits(limits());
    reader.decode().map_err(|_| bad(cmd, "The picture's pixels do not decode; the current fill was kept"))?;
    Ok(())
}

/// Shared insertion/edit parsing; an unrecognized placement keeps the conventional bottom legend.
fn chart_legend(legend: &str) -> LegendPos {
    match legend {
        "none" => LegendPos::None,
        "top" => LegendPos::Top,
        "left" => LegendPos::Left,
        "right" => LegendPos::Right,
        _ => LegendPos::Bottom,
    }
}

/// Largest offset (points) `object.move` accepts from the anchor cell.
const MAX_OBJECT_OFFSET: f64 = 100_000.0;

/// Largest width or height (points) `object.move` and `chart.set` give an object that is not
/// already larger: see [`size_cap`].
const MAX_OBJECT_SIZE: f64 = 10_000.0;

/// The most a command may make a dimension that is `current` now: [`MAX_OBJECT_SIZE`], or the
/// current size when a file made the object larger (the XLSX reader accepts anchors far past the
/// limit). Such an object keeps its size when it is moved and shrinks by what a resize asks, but
/// it never grows further, so hostile input is still capped. Never NaN: `f64::max` drops one.
fn size_cap(current: f32) -> f64 {
    MAX_OBJECT_SIZE.max(f64::from(current))
}

fn insert_symbol(s: &mut Session, p: &Json) -> Result<Json> {
    let ch = str_param(p, "char").unwrap_or("").to_string();
    let d = s.doc()?;
    let at = d.selection.active;
    let cur = d.wb.active().and_then(|sh| sh.cell(at)).map(|c| c.input_text()).unwrap_or_default();
    s.execute("cell.set", json!({"cell": at.a1(), "input": format!("{cur}{ch}")}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_from_whole_columns_uses_the_rows_in_use() {
        // #3114: selecting two whole columns of data refused the chart as "range too large".
        let mut s = Session::new();
        s.new_workbook();
        let values: Vec<Vec<String>> = (1..=5).map(|i| vec![i.to_string(), (i * 10).to_string()]).collect();
        s.execute("range.setValues", json!({"range": "A1:B5", "values": values})).unwrap();
        s.execute("selection.set", json!({"range": "A:B"})).unwrap();
        s.execute("insert.chart", json!({"type": "line"})).unwrap();
        let d = s.doc().unwrap();
        let chart = d.wb.active().unwrap().charts.last().unwrap();
        let values: Vec<&str> = chart.series.iter().map(|x| x.values.as_str()).collect();
        assert_eq!(values, ["Sheet1!$A$1:$A$5", "Sheet1!$B$1:$B$5"]);
        // A block that really is too large still is.
        s.execute("cell.set", json!({"cell": "B600000", "input": "1"})).unwrap();
        assert!(s.execute("insert.chart", json!({"range": "A:B", "type": "line"})).is_err());
        // A bounded block keeps its extent, even where it runs past the data.
        s.execute("insert.chart", json!({"range": "A1:A20", "type": "line"})).unwrap();
        let d = s.doc().unwrap();
        let chart = d.wb.active().unwrap().charts.last().unwrap();
        let values: Vec<&str> = chart.series.iter().map(|x| x.values.as_str()).collect();
        assert_eq!(values, ["Sheet1!$A$1:$A$20"]);
        // A bounded block entirely below the data keeps its extent.
        s.execute("insert.chart", json!({"range": "C700000:C700010", "type": "line"})).unwrap();
        let d = s.doc().unwrap();
        let chart = d.wb.active().unwrap().charts.last().unwrap();
        let values: Vec<&str> = chart.series.iter().map(|x| x.values.as_str()).collect();
        assert_eq!(values, ["Sheet1!$C$700000:$C$700010"]);
    }

    #[test]
    fn chart_data_table_commands_undo_and_follow_live_values() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
        s.execute("chart.addElement", json!({"element": "dataTable", "dataTableKeys": false})).unwrap();
        let get = |s: &Session| s.active().unwrap().wb.active().unwrap().charts[0].clone();
        let table = get(&s).data_table.unwrap();
        assert!(!table.show_keys && table.horizontal_border && table.vertical_border && table.outline);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(get(&s).data_table, None);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(get(&s).data_table, Some(table));
        s.execute("chart.set", json!({"dataTableKeys": true, "dataTableHorizontalBorder": false})).unwrap();
        assert!(get(&s).data_table.as_ref().unwrap().show_keys);
        assert!(!get(&s).data_table.as_ref().unwrap().horizontal_border);
        s.execute("cell.set", json!({"cell": "B2", "input": "=12*3"})).unwrap();
        let d = s.active().unwrap();
        assert_eq!(gridcraft_chart::resolve(&d.wb, 0, &get(&s)).series[0].values[0], Some(36.0));
        s.execute("chart.addElement", json!({"element": "dataTable", "on": false})).unwrap();
        assert_eq!(get(&s).data_table, None);
        // Old JSON documents have no table field.
        let mut json = serde_json::to_value(get(&s)).unwrap();
        json.as_object_mut().unwrap().remove("data_table");
        assert_eq!(serde_json::from_value::<Chart>(json).unwrap().data_table, None);
    }

    #[test]
    fn chartex_guard_includes_series_point_label_pictures() {
        const RED_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP4z8DwHwAFAAH/VscvDQAAAABJRU5ErkJggg==";
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range":"A1","values":[["Category","Value"],["A","1"],["B","2"]]})).unwrap();
        s.execute("insert.chart", json!({"range":"A1:B3","type":"column"})).unwrap();
        let format = |slot: &str| match slot {
            "fill" => json!({"series":{"0":{"label_points":{"0":{"fill":{"picture":{"data":RED_PNG,"mime":"image/png"}}}}}}}),
            _ => json!({"series":{"0":{"label_points":{"0":{"text":{"picture":{"data":RED_PNG,"mime":"image/png"}}}}}}}),
        };
        for slot in ["fill", "text"] {
            s.execute("chart.set", json!({"format": format(slot)})).unwrap();
            let err = s.execute("chart.set", json!({"type":"treemap"})).unwrap_err();
            assert!(err.to_string().contains("Picture fills cannot be saved for this chart type"), "{slot}: {err}");
            let chart = &s.active().unwrap().wb.active().unwrap().charts[0];
            assert_eq!(chart.kind, gridcraft_model::ChartKind::ColumnClustered, "{slot}: the classic chart keeps its kind");
        }
        let err = s.execute("insert.chart", json!({"range":"A1:B3","type":"treemap","format":format("fill")})).unwrap_err();
        assert!(
            err.to_string().contains("Picture fills cannot be saved for this chart type"),
            "insertion rejects the series point-label picture: {err}"
        );
    }

    #[test]
    fn chart_alt_text_validates_limits_and_clears_a_decorative_description() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
        let format = |s: &Session| s.active().unwrap().wb.active().unwrap().charts[0].format.clone();
        s.execute("chart.set", json!({"format": {"alt_title": "Sales", "alt_description": "Quarterly sales"}})).unwrap();
        assert_eq!(format(&s).alt_title.as_deref(), Some("Sales"));
        assert_eq!(format(&s).alt_description.as_deref(), Some("Quarterly sales"));
        // Decorative objects have no description: the same call's description is dropped.
        s.execute("chart.set", json!({"format": {"alt_title": "Sales", "alt_description": "Quarterly sales", "alt_decorative": true}})).unwrap();
        let f = format(&s);
        assert_eq!((f.alt_title.as_deref(), f.alt_description.as_deref(), f.alt_decorative), (Some("Sales"), None, true));
        // Bounds are rejected before the chart or history changes.
        let before = s.active().unwrap().wb.clone();
        let history = s.execute("history.list", json!({})).unwrap();
        for params in [json!({"format": {"alt_title": "t".repeat(256)}}), json!({"format": {"alt_description": "d".repeat(32_768)}})] {
            assert!(s.execute("chart.set", params).is_err());
            assert_eq!(s.active().unwrap().wb, before);
            assert_eq!(s.execute("history.list", json!({})).unwrap(), history);
        }
    }

    #[test]
    fn unchanged_imported_alt_text_does_not_block_unrelated_chart_edits() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
        // Simulate a chart imported from XLSX whose frame alt text exceeds the command limits.
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let active = wb.active_sheet();
        let imported = &mut wb.sheet_mut(active).unwrap().charts[0].format;
        imported.alt_title = Some("t".repeat(256));
        imported.alt_description = Some("d".repeat(32_768));
        let current = s.active().unwrap().wb.active().unwrap().charts[0].format.clone();
        // An unrelated edit resubmits the complete format and succeeds, keeping the imported text.
        let mut edited = current.clone();
        edited.border_width = Some(1.0);
        s.execute("chart.set", json!({"format": serde_json::to_value(&edited).unwrap()})).unwrap();
        let after = s.active().unwrap().wb.active().unwrap().charts[0].format.clone();
        assert_eq!(after.alt_title, current.alt_title);
        assert_eq!(after.alt_description, current.alt_description);
        assert_eq!(after.border_width, Some(1.0));
        // Changing either value to another over-limit string is still rejected.
        let changes: [fn(&mut ChartFormat); 2] = [|f| f.alt_title = Some("u".repeat(256)), |f| f.alt_description = Some("e".repeat(32_768))];
        for change in changes {
            let mut replaced = after.clone();
            change(&mut replaced);
            assert!(s.execute("chart.set", json!({"format": serde_json::to_value(&replaced).unwrap()})).is_err());
        }
    }

    #[test]
    fn chart_effect_lengths_must_be_finite_and_non_negative() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
        let before = s.active().unwrap().wb.clone();
        for effect in [
            json!({"blur": {"radius": -1}}),
            json!({"outer_shadow": {"blur": -0.5}}),
            json!({"outer_shadow": {"distance": -1}}),
            json!({"inner_shadow": {"blur": -1}}),
            json!({"inner_shadow": {"distance": -1}}),
            json!({"glow": {"radius": -1}}),
            json!({"soft_edge": {"radius": -1}}),
            json!({"reflection": {"blur": -1}}),
            json!({"reflection": {"distance": -1}}),
            json!({"reflection": {"start_pos": -1}}),
            json!({"reflection": {"end_pos": -1}}),
            json!({"reflection": {"size_x": -1}}),
            json!({"reflection": {"size_y": -1}}),
            json!({"reflection": {"size_x": 101}}),
            json!({"reflection": {"size_y": 101}}),
            json!({"reflection": {"size_y": 200}}),
            json!({"outer_shadow": {"alpha": 101}}),
            json!({"inner_shadow": {"alpha": 101}}),
            json!({"glow": {"alpha": 101}}),
            json!({"reflection": {"start_alpha": 101}}),
            json!({"reflection": {"end_alpha": 101}}),
            json!({"reflection": {"start_pos": 101}}),
            json!({"reflection": {"end_pos": 101}}),
        ] {
            let result = s.execute("chart.set", json!({"format": {"chart_area": {"effects": effect}}}));
            assert!(result.is_err(), "{effect} must be rejected");
            assert_eq!(s.active().unwrap().wb, before, "{effect} changed the workbook");
        }
        // Zero and positive lengths stay accepted.
        s.execute(
            "chart.set",
            json!({"format": {"chart_area": {"effects": {
                "blur": {"radius": 0},
                "outer_shadow": {"blur": 0, "distance": 0, "alpha": 100},
                "inner_shadow": {"blur": 2, "distance": 1.5, "alpha": 0},
                "glow": {"radius": 3, "alpha": 100},
                "soft_edge": {"radius": 0},
                "reflection": {"blur": 1, "distance": 2, "start_alpha": 0, "end_alpha": 100, "start_pos": 0, "end_pos": 100, "size_x": 50, "size_y": 0}
            }}}}),
        )
        .unwrap();
        // Non-finite lengths are rejected even when they bypass JSON parsing.
        let non_finite: [fn(&mut gridcraft_model::ChartEffects); 6] = [
            |e| e.blur = Some(gridcraft_model::ChartBlur { radius: f32::INFINITY }),
            |e| e.outer_shadow = Some(gridcraft_model::ChartShadow { blur: Some(f32::NAN), ..Default::default() }),
            |e| e.inner_shadow = Some(gridcraft_model::ChartShadow { distance: Some(f32::NEG_INFINITY), ..Default::default() }),
            |e| e.glow = Some(gridcraft_model::ChartGlow { radius: Some(f32::NAN), ..Default::default() }),
            |e| e.soft_edge = Some(gridcraft_model::ChartSoftEdge { radius: f32::INFINITY }),
            |e| e.reflection = Some(gridcraft_model::ChartReflection { size_x: Some(f32::NAN), ..Default::default() }),
        ];
        for mutate in non_finite {
            let mut format = ChartFormat::default();
            mutate(&mut format.chart_area.effects);
            assert!(validate_chart_format("chart.set", &mut format, None).is_err());
        }
    }

    #[test]
    fn unchanged_imported_reflection_size_stays_editable_and_new_sizes_are_in_range() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
        // Simulate an imported chart whose reflection sizes exceed the rendered 0–100% range.
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let active = wb.active_sheet();
        let chart = &mut wb.sheet_mut(active).unwrap().charts[0];
        chart.format.series.insert(
            0,
            gridcraft_model::ChartSeriesFormat {
                effects: gridcraft_model::ChartEffects {
                    reflection: Some(gridcraft_model::ChartReflection { size_x: Some(150.0), size_y: Some(200.0), ..Default::default() }),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let current = s.active().unwrap().wb.active().unwrap().charts[0].format.clone();
        // Resubmitting the unchanged imported sizes is allowed so unrelated edits still work.
        let mut edited = current.clone();
        edited.border_width = Some(1.0);
        s.execute("chart.set", json!({"format": serde_json::to_value(&edited).unwrap()})).unwrap();
        let after = s.active().unwrap().wb.active().unwrap().charts[0].format.clone();
        let reflection = after.series[&0].effects.reflection.clone().expect("imported reflection retained");
        assert_eq!((reflection.size_x, reflection.size_y), (Some(150.0), Some(200.0)), "the unchanged imported sizes are retained");
        // A new or changed size must be in the rendered range.
        let mut changed = after.clone();
        changed.series.get_mut(&0).unwrap().effects.reflection.as_mut().unwrap().size_y = Some(150.0);
        assert!(s.execute("chart.set", json!({"format": serde_json::to_value(&changed).unwrap()})).is_err());
        let mut in_range = after;
        in_range.series.get_mut(&0).unwrap().effects.reflection.as_mut().unwrap().size_y = Some(100.0);
        s.execute("chart.set", json!({"format": serde_json::to_value(&in_range).unwrap()})).unwrap();
    }

    #[test]
    fn unchanged_imported_picture_does_not_block_unrelated_chart_edits() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
        // Simulate an imported chart whose stored picture fails decode validation.
        let bad = gridcraft_model::ChartPictureFill { data: std::sync::Arc::new(vec![1, 2, 3, 4]), mime: "image/png".into(), ..Default::default() };
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let active = wb.active_sheet();
        wb.sheet_mut(active).unwrap().charts[0].format.chart_area.picture = Some(bad.clone());
        let current = s.active().unwrap().wb.active().unwrap().charts[0].format.clone();
        // An unrelated edit resubmits the unchanged format and succeeds.
        let mut edited = current.clone();
        edited.alt_title = Some("Edited".into());
        s.execute("chart.set", json!({"format": serde_json::to_value(&edited).unwrap()})).unwrap();
        let after = s.active().unwrap().wb.active().unwrap().charts[0].format.clone();
        assert_eq!(after.alt_title.as_deref(), Some("Edited"));
        assert_eq!(after.chart_area.picture, Some(bad), "the unchanged stored picture is retained");
        // Replacing it with a new invalid picture is still rejected.
        let mut replaced = after;
        replaced.chart_area.picture =
            Some(gridcraft_model::ChartPictureFill { data: std::sync::Arc::new(vec![9, 9, 9, 9]), mime: "image/png".into(), ..Default::default() });
        assert!(s.execute("chart.set", json!({"format": serde_json::to_value(&replaced).unwrap()})).is_err());
    }

    #[test]
    fn a_same_bytes_picture_with_a_different_crop_is_still_validated() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
        let bad = gridcraft_model::ChartPictureFill { data: std::sync::Arc::new(vec![1, 2, 3, 4]), mime: "image/png".into(), ..Default::default() };
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let active = wb.active_sheet();
        wb.sheet_mut(active).unwrap().charts[0].format.legend.picture = Some(bad.clone());
        let mut edited = s.active().unwrap().wb.active().unwrap().charts[0].format.clone();
        // The legend copy is unchanged and retained; the chart-area copy has another crop and is new.
        edited.chart_area.picture = Some(gridcraft_model::ChartPictureFill { source_rect: Some([0.0, 0.0, 50.0, 50.0]), ..bad });
        let err = s.execute("chart.set", json!({"format": serde_json::to_value(&edited).unwrap()})).unwrap_err();
        assert!(err.to_string().contains("picture"), "the new crop variant is validated: {err}");
    }

    #[test]
    fn chart_type_change_drops_series_kinds_it_does_not_draw() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "A", "B"], ["Q1", 10, 1], ["Q2", 20, 2]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:C3", "type": "combo"})).unwrap();
        let chart = |s: &Session| s.active().unwrap().wb.active().unwrap().charts[0].clone();
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let active = wb.active_sheet();
        if let Some(c) = wb.sheet_mut(active).unwrap().charts.get_mut(0) {
            c.series[0].kind = Some(ChartKind::Area);
            c.series[1].kind = Some(ChartKind::LineMarkers);
        }
        // A new type applies to every series: neither the area nor the markers stay.
        s.execute("chart.set", json!({"type": "line"})).unwrap();
        let c = chart(&s);
        assert_eq!(c.series.iter().map(|x| x.kind).collect::<Vec<_>>(), vec![None, None]);
        assert_eq!((c.series_kind(0), c.series_kind(1)), (ChartKind::Line, ChartKind::Line));
        // Setting the type a chart already has keeps a series' own markers (a file's).
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        if let Some(c) = wb.sheet_mut(active).unwrap().charts.get_mut(0) {
            c.series[1].kind = Some(ChartKind::LineMarkers);
        }
        s.execute("chart.set", json!({"type": "line", "subtype": ""})).unwrap();
        assert_eq!(chart(&s).series_kinds(), vec![ChartKind::Line, ChartKind::LineMarkers]);
        // Trendlines go by the kind each series is drawn as.
        s.execute("chart.set", json!({"type": "pie"})).unwrap();
        assert!(s.execute("chart.addElement", json!({"element": "trendline"})).is_err());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(chart(&s).series[1].kind, Some(ChartKind::LineMarkers));
    }

    /// Adding a trendline to every series of a combo chart works out the series' kinds in one
    /// pass, however many series it holds (a stored chart isn't held to the renderer's limit):
    /// eight times the series is about eight times the work, not sixty-four.
    #[test]
    fn trendlines_for_every_series_are_checked_in_linear_time() {
        let visits = |n: usize| {
            let mut s = Session::new();
            s.new_workbook();
            s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "A"], ["Q1", 10], ["Q2", 20]]})).unwrap();
            s.execute("insert.chart", json!({"range": "A1:B3", "type": "combo"})).unwrap();
            // Line series, then as many column series: asked one at a time, each column series
            // looks back past every line series for the first column series of its group.
            let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
            let active = wb.active_sheet();
            if let Some(c) = wb.sheet_mut(active).unwrap().charts.get_mut(0) {
                let one = c.series[0].clone();
                c.series = (0..2 * n)
                    .map(|i| {
                        let mut se = one.clone();
                        se.kind = Some(if i < n { ChartKind::Line } else { ChartKind::ColumnClustered });
                        se
                    })
                    .collect();
            }
            gridcraft_model::features::work::take_series_visits();
            s.execute("chart.addElement", json!({"element": "trendline"})).unwrap();
            let visits = gridcraft_model::features::work::take_series_visits();
            let c = s.active().unwrap().wb.active().unwrap().charts[0].clone();
            assert!(c.series.iter().all(|se| se.trendlines.len() == 1));
            visits
        };
        let (small, large) = (visits(200), visits(1_600));
        assert!(small >= 400, "every series' kind is worked out: {small}");
        assert!(large < 16 * small, "eight times the series took {large} visits against {small}");
    }

    #[test]
    fn chart_data_table_refuses_unsupported_types_without_changing_history() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:B3", "type": "pie"})).unwrap();
        let before = s.active().unwrap().wb.clone();
        let history = s.execute("history.list", json!({})).unwrap();
        for params in [json!({"dataTable": true}), json!({"dataTableKeys": true}), json!({"dataTable": "yes"})] {
            assert!(s.execute("chart.set", params).is_err());
            assert_eq!(s.active().unwrap().wb, before);
            assert_eq!(s.execute("history.list", json!({})).unwrap(), history);
        }
        assert!(s.execute("chart.addElement", json!({"element": "dataTable"})).is_err());
        s.execute("chart.set", json!({"type": "line", "dataTable": true})).unwrap();
        assert!(s.active().unwrap().wb.active().unwrap().charts[0].data_table.is_some());
        s.execute("chart.set", json!({"type": "scatter"})).unwrap();
        assert!(s.active().unwrap().wb.active().unwrap().charts[0].data_table.is_none());
        s.execute("edit.undo", json!({})).unwrap();
        assert!(s.active().unwrap().wb.active().unwrap().charts[0].data_table.is_some());
    }

    #[test]
    fn insert_submodules_are_compiled() {
        assert!(chart::compiled());
        assert!(cond_format::compiled());
        assert!(links::compiled());
        assert!(objects::compiled());
        assert!(table::compiled());
    }

    #[test]
    fn manage_rules_delete_then_move() {
        let mut s = Session::new();
        s.new_workbook();
        for v in ["1", "2"] {
            let rule = json!({"type": "cellIs", "operator": "greaterThan", "value": v, "preset": "lightRedFill"});
            s.execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": rule})).unwrap();
        }
        // Deleting first left two rules' worth of indices for the move: it panicked.
        s.execute("home.manageRules", json!({"delete": 0, "moveUp": 1})).unwrap();
        s.execute("home.manageRules", json!({"delete": 0, "moveDown": 0})).unwrap();
        let rules = s.execute("home.manageRules", json!({})).unwrap();
        assert_eq!(rules["rules"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn table_without_header_keeps_outside_references() {
        // #1030: the data moved down for the new header row, but formulas outside kept the old addresses.
        let mut s = Session::new();
        s.new_workbook();
        s.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
        s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": "10"})).unwrap();
        s.execute("cell.set", json!({"cell": "A2", "input": "20"})).unwrap();
        s.execute("cell.set", json!({"cell": "B1", "input": "=SUM(A1:A2)"})).unwrap();
        s.execute("cell.set", json!({"cell": "C1", "input": "=A2"})).unwrap();
        s.execute("cell.set", json!({"sheet": "Two", "cell": "A1", "input": "=Sheet1!A2"})).unwrap();
        s.execute("insert.table", json!({"range": "A1:A2", "header": false})).unwrap();
        let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
        assert_eq!(get(&mut s, "A1")["value"], "Column1");
        assert_eq!(get(&mut s, "A2")["value"], json!(10.0));
        assert_eq!(get(&mut s, "B1")["formula"], "=SUM(A2:A3)");
        assert_eq!(get(&mut s, "B1")["value"], json!(30.0));
        assert_eq!(get(&mut s, "C1")["formula"], "=A3");
        assert_eq!(get(&mut s, "C1")["value"], json!(20.0));
        let other = s.execute("cell.get", json!({"sheet": "Two", "cell": "A1"})).unwrap();
        assert_eq!(other["formula"], "=Sheet1!A3");
        assert_eq!(other["value"], json!(20.0));
    }

    #[test]
    fn table_names_refuse_defined_names_and_r1c1() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1:A2", "values": [["h"], ["1"]]})).unwrap();
        s.execute("formulas.defineName", json!({"name": "Rate", "refersTo": "=0.2"})).unwrap();
        s.execute("insert.table", json!({"range": "A1:A2"})).unwrap();
        let e = s.execute("table.rename", json!({"table": "Table1", "name": "Rate"})).unwrap_err();
        assert!(e.to_string().contains("already exists"), "{e}");
        let e = s.execute("table.rename", json!({"table": "Table1", "name": "rate"})).unwrap_err();
        assert!(e.to_string().contains("already exists"), "{e}");
        for n in ["R2C3", "c", "r", "RC", "C5"] {
            let e = s.execute("table.rename", json!({"table": "Table1", "name": n})).unwrap_err();
            assert!(e.to_string().contains("not valid"), "{n}: {e}");
            let e = s.execute("insert.table", json!({"range": "C1:C2", "name": n})).unwrap_err();
            assert!(e.to_string().contains("not valid"), "{n}: {e}");
        }
        s.execute("table.rename", json!({"table": "Table1", "name": "Table1"})).unwrap();
        s.execute("table.rename", json!({"table": "Table1", "name": "Rates"})).unwrap();
    }

    #[test]
    fn colour_scale_thresholds_are_clamped_to_the_percent_range() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute(
            "home.conditionalFormat",
            json!({"range": "A1:A3", "rule": {"type": "colorScale", "stops": [
                {"type": "percent", "value": -5, "color": "#112233"},
                {"type": "percentile", "value": 150, "color": "#445566"},
                {"type": "max", "color": "#778899"},
            ]}}),
        )
        .unwrap();
        let list = s.execute("home.manageRules", json!({})).unwrap();
        let rule: CfRule = serde_json::from_value(list["rules"][0]["rule"].clone()).unwrap();
        let CfRule::ColorScale { stops } = rule else { panic!("expected a colour scale") };
        assert_eq!(
            stops,
            vec![
                (CfValueKind::Percent(0.0), Color::Rgb(0x112233)),
                (CfValueKind::Percentile(100.0), Color::Rgb(0x445566)),
                (CfValueKind::Max, Color::Rgb(0x778899)),
            ]
        );
    }

    #[test]
    fn colour_scale_stops_reject_empty_formulas_and_unknown_types() {
        let mut s = Session::new();
        s.new_workbook();
        let with_stops = |stops: Json| json!({"range": "A1:A3", "rule": {"type": "colorScale", "stops": stops}});
        let err = s
            .execute(
                "home.conditionalFormat",
                with_stops(json!([
                    {"type": "min", "color": "#112233"},
                    {"type": "formula", "value": "  ", "color": "#445566"},
                    {"type": "max", "color": "#778899"},
                ])),
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains("home.conditionalFormat"), "{err}");
        assert!(err.contains("formula"), "{err}");

        let err = s
            .execute(
                "home.conditionalFormat",
                with_stops(json!([
                    {"type": "min", "color": "#112233"},
                    {"type": "median", "value": 50, "color": "#445566"},
                    {"type": "max", "color": "#778899"},
                ])),
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown stop type `median`"), "{err}");
        let rules = s.execute("home.manageRules", json!({})).unwrap();
        assert_eq!(rules["rules"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn colour_scale_rejects_a_stops_value_that_is_not_an_array() {
        let mut s = Session::new();
        s.new_workbook();
        // `stops` present but misshapen used to fall back to the default scale instead of erroring.
        for stops in [json!({}), json!(null), json!("min")] {
            let err = s
                .execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": {"type": "colorScale", "stops": stops}}))
                .unwrap_err()
                .to_string();
            assert!(err.contains("home.conditionalFormat"), "{err}");
            assert!(err.contains("`stops` must be an array"), "{err}");
        }
        let rules = s.execute("home.manageRules", json!({})).unwrap();
        assert_eq!(rules["rules"].as_array().map(Vec::len), Some(0), "an invalid `stops` creates no rule");
    }

    #[test]
    fn colour_scale_formulas_are_stored_verbatim() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute(
            "home.conditionalFormat",
            json!({"range": "A1:A3", "rule": {"type": "colorScale", "stops": [
                {"type": "min", "color": "#112233"},
                {"type": "formula", "value": "=$Z$1", "color": "#445566"},
                {"type": "max", "color": "#778899"},
            ]}}),
        )
        .unwrap();
        let list = s.execute("home.manageRules", json!({})).unwrap();
        let rule: CfRule = serde_json::from_value(list["rules"][0]["rule"].clone()).unwrap();
        let CfRule::ColorScale { stops } = rule else { panic!("expected a colour scale") };
        assert_eq!(stops[1].0, CfValueKind::Formula("=$Z$1".into()));
    }

    #[test]
    fn manage_rules_rejects_a_non_index_edit() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": {"type": "colorScale", "colors": ["#112233", "#778899"]}})).unwrap();
        for bad in [json!("0"), json!(1.5), json!(-1), json!(true)] {
            let err = s
                .execute("home.manageRules", json!({"edit": bad, "rule": {"type": "colorScale", "colors": ["#112233", "#778899"]}}))
                .unwrap_err()
                .to_string();
            assert!(err.contains("`edit` must be a rule index"), "{err}");
        }
        let rules = s.execute("home.manageRules", json!({})).unwrap();
        assert_eq!(rules["rules"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn manage_rules_rejects_an_edit_past_the_last_rule() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": {"type": "colorScale", "colors": ["#112233", "#778899"]}})).unwrap();
        let err = s
            .execute("home.manageRules", json!({"edit": 1, "rule": {"type": "colorScale", "colors": ["#112233", "#778899"]}}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("home.manageRules"), "{err}");
        assert!(err.contains("index 1"), "{err}");
        let rules = s.execute("home.manageRules", json!({})).unwrap();
        assert_eq!(rules["rules"].as_array().map(Vec::len), Some(1), "the failed edit leaves the rule alone");
    }

    #[test]
    fn manage_rules_rejects_an_edit_index_that_does_not_fit_a_usize() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": {"type": "expression", "formula": "A1>2"}})).unwrap();
        // On a 32-bit target this used to cast to zero and replace the rule at index 0.
        let err =
            s.execute("home.manageRules", json!({"edit": 4294967296u64, "rule": {"type": "expression", "formula": "A1>3"}})).unwrap_err().to_string();
        assert!(err.contains("home.manageRules"), "{err}");
        assert!(err.contains("index 4294967296"), "{err}");
        let rule: CfRule = serde_json::from_value(s.execute("home.manageRules", json!({})).unwrap()["rules"][0]["rule"].clone()).unwrap();
        let CfRule::Expression { formula, .. } = rule else { panic!("expected a formula rule, got {rule:?}") };
        assert_eq!(formula, "A1>2", "the failed edit leaves the rule alone");
    }

    #[test]
    fn manage_rules_names_itself_in_a_style_error() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": {"type": "colorScale", "colors": ["#112233", "#778899"]}})).unwrap();
        // A style shared by both commands must name the one that was called.
        let rule = json!({"type": "cellIs", "operator": "greater", "value": 1, "style": {"nope": 1}});
        let err = s.execute("home.manageRules", json!({"edit": 0, "rule": rule.clone()})).unwrap_err().to_string();
        assert!(err.contains("home.manageRules"), "{err}");
        assert!(!err.contains("home.conditionalFormat"), "{err}");
        let err = s.execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": rule})).unwrap_err().to_string();
        assert!(err.contains("home.conditionalFormat"), "{err}");
    }

    #[test]
    fn manage_rules_names_itself_in_a_stop_count_error() {
        let mut s = Session::new();
        s.new_workbook();
        let err = s
            .execute(
                "home.manageRules",
                json!({"edit": 0, "rule": {"type": "colorScale", "stops": [
                    {"type": "min", "color": "#112233"},
                ]}}),
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains("home.manageRules"), "{err}");
    }

    #[test]
    fn a_formula_rule_needs_a_formula_that_parses() {
        let mut s = Session::new();
        s.new_workbook();
        // An empty box used to create a rule that never applies.
        let err =
            s.execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": {"type": "expression", "formula": ""}})).unwrap_err().to_string();
        assert!(err.contains("formula is empty"), "{err}");
        // `=C1>` used to be written as `<formula>C1&gt;</formula>`, which Excel refuses to open.
        let err = s
            .execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": {"type": "expression", "formula": "=C1>"}}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("invalid"), "{err}");
        assert!(err.contains("does not parse"), "{err}");
        let rules = s.execute("home.manageRules", json!({})).unwrap();
        assert_eq!(rules["rules"].as_array().map(Vec::len), Some(0), "a refused rule is not stored");
    }

    #[test]
    fn an_invalid_formula_on_edit_leaves_the_rule_alone() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": {"type": "expression", "formula": "A1>2"}})).unwrap();
        let err = s.execute("home.manageRules", json!({"edit": 0, "rule": {"type": "expression", "formula": "=C1>"}})).unwrap_err().to_string();
        assert!(err.contains("home.manageRules"), "{err}");
        let rule: CfRule = serde_json::from_value(s.execute("home.manageRules", json!({})).unwrap()["rules"][0]["rule"].clone()).unwrap();
        let CfRule::Expression { formula, .. } = rule else { panic!("expected a formula rule, got {rule:?}") };
        assert_eq!(formula, "A1>2");
    }

    #[test]
    fn a_given_stop_value_must_be_a_number() {
        let mut s = Session::new();
        s.new_workbook();
        for ty in ["num", "percent", "percentile"] {
            let err = s
                .execute(
                    "home.conditionalFormat",
                    json!({"range": "A1:A3", "rule": {"type": "colorScale", "stops": [
                        {"type": ty, "value": "5", "color": "#112233"},
                        {"type": "max", "color": "#778899"},
                    ]}}),
                )
                .unwrap_err()
                .to_string();
            assert!(err.contains("home.conditionalFormat"), "{ty}: {err}");
            assert!(err.contains(&format!("`{ty}` stop's `value` must be a number")), "{ty}: {err}");
        }
        // A refused scale stores nothing.
        let rules = s.execute("home.manageRules", json!({})).unwrap();
        assert_eq!(rules["rules"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn an_omitted_stop_value_is_zero() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute(
            "home.conditionalFormat",
            json!({"range": "A1:A3", "rule": {"type": "colorScale", "stops": [
                {"type": "num", "color": "#112233"},
                {"type": "percent", "color": "#445566"},
                {"type": "percentile", "color": "#778899"},
            ]}}),
        )
        .unwrap();
        let list = s.execute("home.manageRules", json!({})).unwrap();
        let rule: CfRule = serde_json::from_value(list["rules"][0]["rule"].clone()).unwrap();
        let CfRule::ColorScale { stops } = rule else { panic!("expected a colour scale") };
        assert_eq!(
            stops,
            vec![
                (CfValueKind::Number(0.0), Color::Rgb(0x112233)),
                (CfValueKind::Percent(0.0), Color::Rgb(0x445566)),
                (CfValueKind::Percentile(0.0), Color::Rgb(0x778899)),
            ]
        );
    }

    #[test]
    fn colour_scale_stops_keep_their_thresholds_and_can_be_edited() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute(
            "home.conditionalFormat",
            json!({"range": "A1:A3", "rule": {"type": "colorScale", "stops": [
                {"type": "min", "color": "#112233"},
                {"type": "num", "value": 5, "color": "#445566"},
                {"type": "percentile", "value": 90, "color": "#778899"},
            ]}}),
        )
        .unwrap();
        let list = s.execute("home.manageRules", json!({})).unwrap();
        let rule: CfRule = serde_json::from_value(list["rules"][0]["rule"].clone()).unwrap();
        let stops = match rule {
            CfRule::ColorScale { stops } => stops,
            _ => Vec::new(),
        };
        assert_eq!(
            stops,
            vec![
                (CfValueKind::Min, Color::Rgb(0x112233)),
                (CfValueKind::Number(5.0), Color::Rgb(0x445566)),
                (CfValueKind::Percentile(90.0), Color::Rgb(0x778899)),
            ]
        );

        s.execute(
            "home.manageRules",
            json!({"edit": 0, "rule": {"type": "colorScale", "stops": [
                {"type": "formula", "value": "$B$1", "color": "#ABCABC"},
                {"type": "max", "color": "#DEFDEF"},
            ]}}),
        )
        .unwrap();
        let list = s.execute("home.manageRules", json!({})).unwrap();
        let rule: CfRule = serde_json::from_value(list["rules"][0]["rule"].clone()).unwrap();
        let stops = match rule {
            CfRule::ColorScale { stops } => stops,
            _ => Vec::new(),
        };
        assert_eq!(stops, vec![(CfValueKind::Formula("$B$1".into()), Color::Rgb(0xABCABC)), (CfValueKind::Max, Color::Rgb(0xDEFDEF))]);
    }
}
