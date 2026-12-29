//! DrawingML effects (`a:effectLst`) in the classic chart part: native read/write, round trips,
//! units, and native-over-extension precedence.

use gridcraft_model::{
    Anchor, Chart, ChartBlur, ChartEffects, ChartFormat, ChartGlow, ChartKind, ChartReflection, ChartSeriesFormat, ChartShadow, ChartSoftEdge,
    ChartSurface, ChartTextFormat, LegendPos, Series, Workbook,
};

const EXT_URI: &str = "{CE01AC23-6FC7-453A-BE98-475249444346}";

fn chart() -> Chart {
    Chart {
        id: 1,
        kind: ChartKind::ColumnClustered,
        anchor: Anchor::default(),
        title: Some("Effects".into()),
        series: vec![Series { categories: Some("{1,2,3}".into()), values: "{1,2,3}".into(), ..Default::default() }],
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
        format: ChartFormat::default(),
    }
}

fn write(ch: &Chart) -> String {
    crate::chart::write_chart(&Workbook::default(), 0, ch, "Book1")
}

fn read(xml: &str) -> Chart {
    crate::chart::read_chart(&crate::xml::parse(xml.as_bytes()).expect("chart XML")).expect("chart").0
}

/// The written chart without its GridCraft extension, so only native DrawingML is read back.
fn native_only(xml: &str) -> String {
    xml.split("<c:extLst>").next().unwrap_or(xml).to_owned() + "</c:chartSpace>"
}

/// A minimal bar chart with optional native effects on the chart area, the series, and the title
/// run, plus an optional format extension.
fn native_chart(root_sp: &str, ser_sp: &str, title_rpr: &str, ext_json: Option<&str>) -> String {
    let ext = ext_json
        .map(|json| {
            format!(r#"<c:extLst><c:ext uri="{EXT_URI}"><gc:format xmlns:gc="urn:gridcraft:chart-format:1">{json}</gc:format></c:ext></c:extLst>"#)
        })
        .unwrap_or_default();
    let title = if title_rpr.is_empty() {
        String::new()
    } else {
        format!(r#"<c:title><c:tx><c:rich><a:p><a:r>{title_rpr}<a:t>Effects</a:t></a:r></a:p></c:rich></c:tx></c:title>"#)
    };
    format!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart>{title}<c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/><c:ser><c:idx val="0"/><c:order val="0"/>{ser_sp}</c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx></c:plotArea></c:chart>{root_sp}{ext}</c:chartSpace>"#
    )
}

fn full_outer_shadow() -> ChartShadow {
    ChartShadow {
        color: Some([0, 0, 0, 255]),
        alpha: Some(35),
        blur: Some(5.0),
        distance: Some(3.0),
        direction: Some(90.0),
        align: Some("b".into()),
        rotate_with_shape: Some(false),
    }
}

#[test]
fn each_effect_round_trips_on_a_surface_a_series_and_a_title() {
    let one_of_each = [
        ChartEffects { blur: Some(ChartBlur { radius: 1.25 }), ..Default::default() },
        ChartEffects { outer_shadow: Some(ChartShadow { blur: Some(2.0), ..Default::default() }), ..Default::default() },
        ChartEffects { inner_shadow: Some(ChartShadow { distance: Some(1.5), ..Default::default() }), ..Default::default() },
        ChartEffects { glow: Some(ChartGlow { radius: Some(4.0), ..Default::default() }), ..Default::default() },
        ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 0.75 }), ..Default::default() },
        ChartEffects { reflection: Some(ChartReflection { end_alpha: Some(10), ..Default::default() }), ..Default::default() },
    ];
    for effects in one_of_each {
        let mut ch = chart();
        ch.format.chart_area = ChartSurface { effects: effects.clone(), ..Default::default() };
        ch.format.series.insert(0, ChartSeriesFormat { effects: effects.clone(), ..Default::default() });
        ch.format.text.insert("title".into(), ChartTextFormat { effects: effects.clone(), ..Default::default() });

        // DrawingML requires a colour child on a glow and on a shadow, so an automatic effect is
        // written with the renderer's default colour and reads back explicit.
        let written_back = {
            let mut e = effects.clone();
            if let Some(s) = e.outer_shadow.as_mut() {
                s.color.get_or_insert([0, 0, 0, 255]);
            }
            if let Some(s) = e.inner_shadow.as_mut() {
                s.color.get_or_insert([0, 0, 0, 255]);
            }
            if let Some(g) = e.glow.as_mut() {
                g.color.get_or_insert([89, 89, 89, 255]);
            }
            e
        };
        let xml = write(&ch);
        let back = read(&native_only(&xml));
        assert_eq!(back.format.chart_area.effects, written_back, "{xml}");
        assert_eq!(back.format.series[&0].effects, written_back, "{xml}");
        assert_eq!(back.format.text["title"].effects, written_back, "{xml}");
    }
}

#[test]
fn units_opacity_and_angles_are_written_and_read_back() {
    let shadow = full_outer_shadow();
    let glow = ChartGlow { color: Some([68, 114, 196, 255]), alpha: Some(40), radius: Some(5.0) };
    let mut ch = chart();
    ch.format.chart_area = ChartSurface {
        effects: ChartEffects { outer_shadow: Some(shadow.clone()), glow: Some(glow.clone()), ..Default::default() },
        ..Default::default()
    };

    let xml = write(&ch);
    assert!(
        xml.contains(
            r#"<a:outerShdw blurRad="63500" dist="38100" dir="5400000" algn="b" rotWithShape="0"><a:srgbClr val="000000"><a:alpha val="35000"/></a:srgbClr></a:outerShdw>"#
        ),
        "{xml}"
    );
    assert!(xml.contains(r#"<a:glow rad="63500"><a:srgbClr val="4472C4"><a:alpha val="40000"/></a:srgbClr></a:glow>"#), "{xml}");
    assert_eq!(xml.matches("<a:effectLst>").count(), 1, "one surface effect list");

    let back = read(&native_only(&xml));
    assert_eq!(back.format.chart_area.effects.outer_shadow, Some(shadow));
    assert_eq!(back.format.chart_area.effects.glow, Some(glow));
}

#[test]
fn reflection_attributes_round_trip_in_drawing_units() {
    let reflection = ChartReflection {
        blur: Some(1.5),
        start_alpha: Some(80),
        end_alpha: Some(0),
        start_pos: Some(0.0),
        end_pos: Some(3.0),
        distance: Some(2.0),
        direction: Some(90.0),
        size_x: Some(100.0),
        size_y: Some(50.0),
        rotate_with_shape: Some(false),
    };
    let effects = ChartEffects { reflection: Some(reflection.clone()), ..Default::default() };
    let mut ch = chart();
    ch.format.plot_area = ChartSurface { effects: effects.clone(), ..Default::default() };

    let xml = write(&ch);
    assert!(
        xml.contains(
            r#"<a:reflection blurRad="19050" stA="80000" stPos="0" endA="0" endPos="3000" dist="25400" dir="5400000" sx="100000" sy="50000" rotWithShape="0"/>"#
        ),
        "{xml}"
    );
    assert_eq!(read(&native_only(&xml)).format.plot_area.effects, effects);
}

#[test]
fn reflection_stop_positions_follow_drawingml_percentages() {
    // The UI preset uses end_pos = 100 (%): DrawingML writes fixed percentages (1000ths of %),
    // not EMU lengths, and an imported file's stPos/endPos read back as percentages.
    let effects =
        ChartEffects { reflection: Some(ChartReflection { start_pos: Some(0.0), end_pos: Some(100.0), ..Default::default() }), ..Default::default() };
    let mut ch = chart();
    ch.format.plot_area = ChartSurface { effects, ..Default::default() };
    let xml = write(&ch);
    assert!(xml.contains(r#"<a:reflection stPos="0" endPos="100000"/>"#), "{xml}");

    let native = native_chart("", "", "", None)
        .replace("<c:plotArea>", r#"<c:plotArea><c:spPr><a:effectLst><a:reflection stPos="10000" endPos="50000"/></a:effectLst></c:spPr>"#);
    let reflection = read(&native).format.plot_area.effects.reflection.expect("reflection");
    assert_eq!(reflection.start_pos, Some(10.0));
    assert_eq!(reflection.end_pos, Some(50.0));
}

#[test]
fn out_of_range_reflection_stops_are_bounded_at_export_and_import() {
    let effects = ChartEffects {
        reflection: Some(ChartReflection {
            start_pos: Some(150.0),
            end_pos: Some(250.0),
            size_x: Some(150.0),
            size_y: Some(200.0),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut ch = chart();
    ch.format.plot_area = ChartSurface { effects, ..Default::default() };
    let xml = write(&ch);
    assert!(xml.contains(r#"stPos="100000""#), "stPos is bounded to 100%: {xml}");
    assert!(xml.contains(r#"endPos="100000""#), "endPos is bounded to 100%: {xml}");
    assert!(xml.contains(r#"sx="150000""#), "sx keeps its own range: {xml}");
    assert!(xml.contains(r#"sy="200000""#), "sy keeps its own range: {xml}");

    let native = native_chart("", "", "", None).replace(
        "<c:plotArea>",
        r#"<c:plotArea><c:spPr><a:effectLst><a:reflection stPos="150000" endPos="250000" sx="150000" sy="200000"/></a:effectLst></c:spPr>"#,
    );
    let back = read(&native);
    let reflection = back.format.plot_area.effects.reflection.clone().expect("reflection");
    assert_eq!(reflection.start_pos, Some(100.0), "imported stPos is bounded");
    assert_eq!(reflection.end_pos, Some(100.0), "imported endPos is bounded");
    assert_eq!(reflection.size_x, Some(150.0), "imported sx is not capped");
    assert_eq!(reflection.size_y, Some(200.0), "imported sy is not capped");
    let xml = write(&back);
    assert!(xml.contains(r#"stPos="100000""#) && xml.contains(r#"endPos="100000""#), "re-export stays in range: {xml}");
    assert!(xml.contains(r#"sx="150000""#) && xml.contains(r#"sy="200000""#), "re-export keeps sx/sy: {xml}");
}

#[test]
fn blur_and_soft_edge_radii_round_trip() {
    let effects = ChartEffects { blur: Some(ChartBlur { radius: 2.5 }), soft_edge: Some(ChartSoftEdge { radius: 4.0 }), ..Default::default() };
    let mut ch = chart();
    ch.format.chart_area = ChartSurface { effects: effects.clone(), ..Default::default() };

    let xml = write(&ch);
    assert!(xml.contains(r#"<a:effectLst><a:blur rad="31750"/><a:softEdge rad="50800"/></a:effectLst>"#), "{xml}");
    assert_eq!(read(&native_only(&xml)).format.chart_area.effects, effects);
}

#[test]
fn a_default_chart_writes_no_effect_list() {
    let xml = write(&chart());
    assert!(!xml.contains("effectLst"), "{xml}");
}

#[test]
fn native_effects_override_the_extension() {
    let stored = ChartFormat {
        chart_area: ChartSurface {
            effects: ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 2.0 }), ..Default::default() },
            ..Default::default()
        },
        series: [(
            0,
            ChartSeriesFormat {
                effects: ChartEffects { glow: Some(ChartGlow { radius: Some(9.0), ..Default::default() }), ..Default::default() },
                ..Default::default()
            },
        )]
        .into_iter()
        .collect(),
        text: [(
            "title".into(),
            ChartTextFormat { effects: ChartEffects { blur: Some(ChartBlur { radius: 3.0 }), ..Default::default() }, ..Default::default() },
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    let json = serde_json::to_string(&stored).unwrap();

    let native_shadow = |alpha| {
        format!(
            r#"<c:spPr><a:effectLst><a:outerShdw blurRad="25400" dist="12700" dir="0"><a:srgbClr val="FF0000"><a:alpha val="{alpha}"/></a:srgbClr></a:outerShdw></a:effectLst></c:spPr>"#
        )
    };
    let native_glow = r#"<c:spPr><a:effectLst><a:glow rad="127000"><a:srgbClr val="00FF00"/></a:glow></a:effectLst></c:spPr>"#;
    let native_glow = native_glow.to_string();
    let native_title = r#"<a:rPr><a:effectLst><a:blur rad="25400"/></a:effectLst></a:rPr>"#;

    let native = native_chart(&native_shadow(35000), &native_glow, native_title, Some(&json));
    let chart = read(&native);
    let shadow = chart.format.chart_area.effects.outer_shadow.expect("native outer shadow");
    assert_eq!(shadow.color, Some([255, 0, 0, 255]));
    assert_eq!(shadow.alpha, Some(35));
    assert_eq!(chart.format.chart_area.effects.soft_edge, None, "native effects replace the stored block");
    assert_eq!(chart.format.series[&0].effects.glow.as_ref().and_then(|glow| glow.radius), Some(10.0));
    assert_eq!(chart.format.text["title"].effects.blur.as_ref().map(|blur| blur.radius), Some(2.0));

    // With no native effect list, the stored extension effects survive.
    let extension_only = native_chart("", "", "", Some(&json));
    let chart = read(&extension_only);
    assert_eq!(chart.format.chart_area.effects, stored.chart_area.effects);
    assert_eq!(chart.format.series[&0].effects, stored.series[&0].effects);
    assert_eq!(chart.format.text["title"].effects, stored.text["title"].effects);
}

/// An automatic effect still exports the colour child DrawingML requires.
#[test]
fn an_automatic_effect_exports_its_required_colour_child() {
    let mut c = chart();
    c.format.chart_area.effects = ChartEffects {
        outer_shadow: Some(ChartShadow { distance: Some(3.0), ..Default::default() }),
        glow: Some(ChartGlow { radius: Some(6.0), ..Default::default() }),
        ..Default::default()
    };
    let xml = write(&c);
    let shadow = xml.split("<a:outerShdw").nth(1).expect("outer shadow");
    assert!(shadow.contains("<a:srgbClr"), "a shadow without a colour is invalid: <a:outerShdw{shadow}");
    let glow = xml.split("<a:glow").nth(1).expect("glow");
    assert!(glow.contains("<a:srgbClr"), "a glow without a colour is invalid: <a:glow{glow}");
    let back = read(&xml);
    let shadow = back.format.chart_area.effects.outer_shadow.expect("round-tripped shadow");
    assert_eq!(shadow.color, None, "the automatic shadow stays automatic on reopen");
    let glow = back.format.chart_area.effects.glow.expect("round-tripped glow");
    assert_eq!(glow.color, None, "the automatic glow stays automatic on reopen");
}

#[test]
fn an_automatic_glow_uses_each_elements_colour() {
    let glow = ChartEffects { glow: Some(ChartGlow { radius: Some(4.0), ..Default::default() }), ..Default::default() };
    let mut ch = chart();
    ch.format.chart_area = ChartSurface { fill: Some([255, 0, 0, 255]), effects: glow.clone(), ..Default::default() };
    ch.format.series.insert(0, ChartSeriesFormat { fill_color: Some([0, 0, 255, 255]), effects: glow.clone(), ..Default::default() });
    ch.format.text.insert("title".into(), ChartTextFormat { color: Some([0, 255, 0, 255]), effects: glow, ..Default::default() });
    let xml = write(&ch);
    assert!(xml.contains(r#"<a:glow rad="50800"><a:srgbClr val="FF0000"/></a:glow>"#), "chart area glow: {xml}");
    assert!(xml.contains(r#"<a:glow rad="50800"><a:srgbClr val="0000FF"/></a:glow>"#), "series glow: {xml}");
    assert!(xml.contains(r#"<a:glow rad="50800"><a:srgbClr val="00FF00"/></a:glow>"#), "title glow: {xml}");
}

#[test]
fn a_no_effects_role_keeps_its_empty_effect_list_in_native_xml() {
    let mut ch = chart();
    ch.format.text.insert("title".into(), ChartTextFormat { effects_explicit: true, ..Default::default() });
    let xml = write(&ch);
    let native = native_only(&xml);
    let title = native.split("<c:title>").nth(1).expect("title");
    assert!(title.contains("<a:effectLst/>"), "native title carries the explicit clear: {title}");
    let back = read(&native);
    let stored = &back.format.text["title"];
    assert!(stored.effects_explicit && stored.effects.is_default(), "explicit No Effects round-trips natively");
}

#[test]
fn an_explicit_no_effects_point_label_survives_a_native_roundtrip() {
    let mut ch = chart();
    ch.data_labels = true;
    let mut labels = gridcraft_model::ChartDataLabels::default();
    labels
        .points
        .insert(0, gridcraft_model::ChartPointLabels { fill: ChartSurface { effects_explicit: true, ..Default::default() }, ..Default::default() });
    ch.format.data_label_options = Some(labels);
    let xml = write(&ch);
    let native = native_only(&xml);
    assert!(native.contains("<c:dLbl>") && native.contains("<a:effectLst/>"), "point label writes an empty effect list: {native}");
    let back = read(&native);
    let label = back.format.data_label_options.as_ref().and_then(|l| l.points.get(&0)).expect("point label");
    assert!(label.fill.effects_explicit && label.fill.effects.is_default(), "the explicit clear survives natively");
}

#[test]
fn a_partial_point_label_effect_overlay_survives_save_and_reopen() {
    let mut ch = chart();
    ch.data_labels = true;
    let labels = gridcraft_model::ChartDataLabels {
        fill: ChartSurface {
            effects: ChartEffects {
                glow: Some(ChartGlow { color: Some([10, 20, 30, 255]), radius: Some(4.0), ..Default::default() }),
                ..Default::default()
            },
            ..Default::default()
        },
        points: [(
            0,
            gridcraft_model::ChartPointLabels {
                fill: ChartSurface { effects: ChartEffects { outer_shadow: Some(full_outer_shadow()), ..Default::default() }, ..Default::default() },
                ..Default::default()
            },
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    ch.format.data_label_options = Some(labels);
    let xml = write(&ch);
    let back = read(&xml);
    let options = back.format.data_label_options.as_ref().expect("label options");
    assert!(options.fill.effects.glow.is_some(), "the chart-wide label glow survives: {xml}");
    let label = options.points.get(&0).expect("point 0");
    assert_eq!(label.fill.effects.outer_shadow, Some(full_outer_shadow()), "the point shadow survives: {xml}");
    assert!(!label.fill.effects_explicit, "the unchanged partial overlay keeps inheriting the label glow: {xml}");
}

#[test]
fn an_unchanged_native_effect_list_keeps_the_stored_surface_flag() {
    let mut ch = chart();
    ch.format.chart_area = ChartSurface {
        effects: ChartEffects { outer_shadow: Some(ChartShadow { blur: Some(2.0), ..Default::default() }), ..Default::default() },
        ..Default::default()
    };
    let xml = write(&ch);
    assert!(xml.contains(r#"<a:outerShdw blurRad="25400"><a:srgbClr val="000000"/></a:outerShdw>"#), "{xml}");
    // An external save restates the unchanged full opacity explicitly.
    let xml = xml.replace(
        r#"<a:outerShdw blurRad="25400"><a:srgbClr val="000000"/></a:outerShdw>"#,
        r#"<a:outerShdw blurRad="25400"><a:srgbClr val="000000"><a:alpha val="100000"/></a:srgbClr></a:outerShdw>"#,
    );
    let back = read(&xml);
    let shadow = back.format.chart_area.effects.outer_shadow.expect("outer shadow");
    assert_eq!(shadow.blur, Some(2.0));
    assert_eq!(shadow.alpha, None, "the stored automatic opacity stays in the model");
    assert!(!back.format.chart_area.effects_explicit, "an unchanged native list keeps the stored partial-overlay flag: {xml}");
}

#[test]
fn an_externally_restated_opacity_keeps_the_point_overlay_partial() {
    let mut ch = chart();
    ch.data_labels = true;
    let labels = gridcraft_model::ChartDataLabels {
        fill: ChartSurface {
            effects: ChartEffects {
                glow: Some(ChartGlow { color: Some([10, 20, 30, 255]), radius: Some(4.0), ..Default::default() }),
                ..Default::default()
            },
            ..Default::default()
        },
        points: [(
            0,
            gridcraft_model::ChartPointLabels {
                fill: ChartSurface {
                    effects: ChartEffects { outer_shadow: Some(ChartShadow { blur: Some(2.0), ..Default::default() }), ..Default::default() },
                    ..Default::default()
                },
                ..Default::default()
            },
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    ch.format.data_label_options = Some(labels);
    let xml = write(&ch);
    assert!(xml.contains(r#"<a:outerShdw blurRad="25400"><a:srgbClr val="000000"/></a:outerShdw>"#), "{xml}");
    // The external save states the same opacity explicitly on the point's shadow.
    let xml = xml.replace(
        r#"<a:outerShdw blurRad="25400"><a:srgbClr val="000000"/></a:outerShdw>"#,
        r#"<a:outerShdw blurRad="25400"><a:srgbClr val="000000"><a:alpha val="100000"/></a:srgbClr></a:outerShdw>"#,
    );
    let back = read(&xml);
    let options = back.format.data_label_options.as_ref().expect("label options");
    assert!(options.fill.effects.glow.is_some(), "the chart-wide label glow survives: {xml}");
    let label = options.points.get(&0).expect("point 0");
    assert_eq!(label.fill.effects.outer_shadow.as_ref().and_then(|shadow| shadow.alpha), None);
    assert!(!label.fill.effects_explicit, "the restated opacity keeps the partial overlay inheriting the label glow: {xml}");
}

#[test]
fn a_reproduced_native_glow_keeps_the_stored_automatic_colour() {
    let mut ch = chart();
    ch.format.chart_area = ChartSurface {
        fill: Some([10, 20, 30, 255]),
        effects: ChartEffects { glow: Some(ChartGlow { radius: Some(4.0), ..Default::default() }), ..Default::default() },
        ..Default::default()
    };
    let xml = write(&ch);
    // The writer states the fill colour as the glow's required colour child.
    assert!(xml.contains(r#"<a:glow rad="50800"><a:srgbClr val="0A141E"/></a:glow>"#), "{xml}");
    let back = read(&xml);
    let glow = back.format.chart_area.effects.glow.as_ref().expect("glow");
    assert_eq!(glow.radius, Some(4.0));
    assert_eq!(glow.color, None, "the stored automatic glow stays automatic: {xml}");
}

#[test]
fn a_fractionally_rounded_shadow_radius_keeps_the_point_overlay_partial() {
    let mut ch = chart();
    ch.data_labels = true;
    let labels = gridcraft_model::ChartDataLabels {
        fill: ChartSurface {
            effects: ChartEffects {
                glow: Some(ChartGlow { color: Some([10, 20, 30, 255]), radius: Some(4.0), ..Default::default() }),
                ..Default::default()
            },
            ..Default::default()
        },
        points: [(
            0,
            gridcraft_model::ChartPointLabels {
                fill: ChartSurface {
                    effects: ChartEffects { outer_shadow: Some(ChartShadow { blur: Some(1.2345), ..Default::default() }), ..Default::default() },
                    ..Default::default()
                },
                ..Default::default()
            },
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    ch.format.data_label_options = Some(labels);
    let xml = write(&ch);
    // 1.2345 pt is written as 15678 EMU (about 1.2344881 pt) and read back rounded.
    assert!(xml.contains(r#"<a:outerShdw blurRad="15678">"#), "{xml}");
    let back = read(&xml);
    let options = back.format.data_label_options.as_ref().expect("label options");
    assert!(options.fill.effects.glow.is_some(), "the chart-wide label glow survives: {xml}");
    let label = options.points.get(&0).expect("point 0");
    assert!(!label.fill.effects_explicit, "the rounded shadow keeps the partial overlay: {xml}");
}

#[test]
fn an_option_owned_automatic_glow_keeps_its_colourless_ownership() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.data_label_options = Some(gridcraft_model::ChartDataLabels {
        text: ChartTextFormat {
            color: Some([10, 20, 30, 255]),
            effects: ChartEffects { glow: Some(ChartGlow { radius: Some(4.0), ..Default::default() }), ..Default::default() },
            ..Default::default()
        },
        ..Default::default()
    });
    let xml = write(&ch);
    let back = read(&xml);
    let options = back.format.data_label_options.as_ref().expect("label options");
    let glow = options.text.effects.glow.as_ref().expect("the option glow stays on the options");
    assert_eq!(glow.radius, Some(4.0));
    assert_eq!(glow.color, None, "the option glow keeps its automatic colour: {xml}");
    assert!(back.format.text.get("data_labels").is_none_or(|role| role.effects.is_default()), "the role does not take the option glow: {xml}");
}

#[test]
fn an_option_owned_effect_clear_keeps_the_underlying_role() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.text.insert(
        "chart".into(),
        ChartTextFormat { effects: ChartEffects { outer_shadow: Some(full_outer_shadow()), ..Default::default() }, ..Default::default() },
    );
    ch.format.data_label_options =
        Some(gridcraft_model::ChartDataLabels { text: ChartTextFormat { effects_explicit: true, ..Default::default() }, ..Default::default() });
    let xml = write(&ch);
    let mut back = read(&xml);
    assert!(back.format.data_label_style().effects.is_default(), "the option clears the labels: {xml}");
    assert!(back.format.text_style("data_labels").effects.outer_shadow.is_some(), "the clear stays owned by the option: {xml}");
    back.format.data_label_options = None;
    assert!(back.format.data_label_style().effects.outer_shadow.is_some(), "removing the option restores the chart shadow: {xml}");
}

#[test]
fn an_empty_native_label_effect_list_clears_the_role_without_options() {
    let json = r#"{"text":{"chart":{"effects":{"outer_shadow":{"color":[0,0,0,255],"blur":2.0}}}}}"#;
    let native = native_chart("", "", "", Some(json)).replace(
        "</c:ser>",
        r#"</c:ser><c:dLbls><c:showVal val="1"/><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr><a:effectLst/></a:defRPr></a:pPr><a:endParaRPr lang="en-US"/></a:p></c:txPr></c:dLbls>"#,
    );
    let back = read(&native);
    let role = back.format.text.get("data_labels").expect("the explicit empty effect list keeps the role");
    assert!(role.effects_explicit && role.effects.is_default(), "the role carries the explicit No Effects");
    assert!(back.format.text_style("data_labels").effects.is_default(), "the chart-wide text shadow stays cleared");
    assert!(back.format.text.get("chart").and_then(|chart| chart.effects.outer_shadow.as_ref()).is_some(), "the chart role keeps its shadow");
}
