//! DrawingML effects (`a:effectLst`) in the classic chart part: native read/write, round trips,
//! units, and native-over-extension precedence.

use gridcraft_model::{
    Anchor, Chart, ChartBlur, ChartEffects, ChartFormat, ChartGlow, ChartKind, ChartPointLabels, ChartReflection, ChartSeriesFormat, ChartShadow,
    ChartSoftEdge, ChartSurface, ChartTextFormat, LegendPos, Series, Workbook,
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
        three_d: None,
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
        end_pos: Some(50.0),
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
            r#"<a:reflection blurRad="19050" stA="80000" stPos="0" endA="0" endPos="50000" dist="25400" dir="5400000" sx="100000" sy="50000" rotWithShape="0"/>"#
        ),
        "{xml}"
    );
    assert_eq!(read(&native_only(&xml)).format.plot_area.effects, effects);
}

#[test]
fn inner_shadow_keeps_rot_with_shape() {
    let shadow = ChartShadow {
        color: Some([0, 0, 0, 255]),
        alpha: Some(35),
        blur: Some(5.0),
        distance: Some(3.0),
        direction: Some(90.0),
        align: None,
        rotate_with_shape: Some(true),
    };
    let mut ch = chart();
    ch.format.chart_area = ChartSurface { effects: ChartEffects { inner_shadow: Some(shadow.clone()), ..Default::default() }, ..Default::default() };

    let xml = write(&ch);
    assert!(xml.contains(r#"<a:innerShdw blurRad="63500" dist="38100" dir="5400000">"#), "{xml}");
    assert!(
        !xml.split("<a:innerShdw").nth(1).is_some_and(|rest| rest.split('>').next().is_some_and(|tag| tag.contains("rotWithShape"))),
        "CT_InnerShadowEffect has no rotWithShape attribute: {xml}"
    );
    assert!(xml.contains(r#""rotate_with_shape":true"#), "the flag stays in the GridCraft extension: {xml}");
    assert_eq!(
        read(&xml).format.chart_area.effects.inner_shadow,
        Some(shadow),
        "the extension preserves the inner shadow's rotWithShape across the native merge"
    );
}

#[test]
fn inner_shadow_rotation_survives_text_role_and_point_label_merges() {
    let shadow = ChartShadow {
        color: Some([0, 0, 0, 255]),
        alpha: Some(35),
        blur: Some(5.0),
        distance: Some(3.0),
        direction: Some(90.0),
        align: None,
        rotate_with_shape: Some(true),
    };
    let effects = ChartEffects { inner_shadow: Some(shadow.clone()), ..Default::default() };
    let mut ch = chart();
    ch.format.text.insert("title".into(), ChartTextFormat { effects: effects.clone(), ..Default::default() });
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            label_points: [(
                0,
                ChartPointLabels {
                    fill: ChartSurface { effects: effects.clone(), ..Default::default() },
                    text: ChartTextFormat { effects: effects.clone(), ..Default::default() },
                    ..Default::default()
                },
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        },
    );

    let xml = write(&ch);
    assert!(
        !xml.contains(r#"<a:innerShdw blurRad="63500" dist="38100" dir="5400000" rotWithShape"#),
        "inner-shadow XML never carries rotWithShape: {xml}"
    );
    let back = read(&xml);
    assert_eq!(
        back.format.text["title"].effects.inner_shadow,
        Some(shadow.clone()),
        "the text-role merge keeps the stored inner-shadow rotation flag"
    );
    let point = &back.format.series[&0].label_points[&0];
    assert_eq!(point.fill.effects.inner_shadow, Some(shadow.clone()), "the point-label fill merge keeps the stored inner-shadow rotation flag");
    assert_eq!(point.text.effects.inner_shadow, Some(shadow), "the point-label text merge keeps the stored inner-shadow rotation flag");
}

#[test]
fn an_empty_native_effect_list_still_clears_the_stored_inner_shadow() {
    let shadow = ChartShadow {
        color: Some([0, 0, 0, 255]),
        blur: Some(5.0),
        distance: Some(3.0),
        direction: Some(90.0),
        rotate_with_shape: Some(true),
        ..Default::default()
    };
    let effects = ChartEffects { inner_shadow: Some(shadow), ..Default::default() };
    let stored = ChartFormat {
        // A non-effect property keeps the role alive after the empty native effect list clears
        // the shadow; sanitize_chart_format drops an all-default entry.
        text: [("title".into(), ChartTextFormat { size: Some(22.0), effects: effects.clone(), ..Default::default() })].into_iter().collect(),
        series: [(
            0,
            ChartSeriesFormat {
                label_points: [(
                    0,
                    ChartPointLabels { show_value: Some(true), text: ChartTextFormat { effects, ..Default::default() }, ..Default::default() },
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            },
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    let json = serde_json::to_string(&stored).unwrap();
    let title_rpr = r#"<a:rPr><a:effectLst/></a:rPr>"#;
    let ser_sp = r#"<c:dLbls><c:dLbl><c:idx val="0"/><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr><a:effectLst/></a:defRPr></a:pPr></a:p></c:txPr></c:dLbl></c:dLbls>"#;
    let native = native_chart("", ser_sp, title_rpr, Some(&json));
    let chart = read(&native);
    assert_eq!(chart.format.text["title"].effects, ChartEffects::default(), "an empty native title effectLst clears the stored shadow");
    assert_eq!(
        chart.format.series[&0].label_points[&0].text.effects,
        ChartEffects::default(),
        "an empty native point-label effectLst clears the stored shadow"
    );
}

#[test]
fn native_axis_scaling_and_number_format_override_the_extension() {
    let extension = crate::chart::format_extension(
        &gridcraft_model::ChartFormat {
            y_axis: gridcraft_model::ChartAxis { logarithmic: true, number_format: Some("0.0".into()), ..Default::default() },
            ..Default::default()
        },
        "c",
    );
    let xml = format!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:axPos val="b"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:axPos val="l"/><c:numFmt formatCode="0.00%" sourceLinked="false"/><c:crossAx val="1"/></c:valAx></c:plotArea></c:chart>{extension}</c:chartSpace>"#
    );
    let ch = read(&xml);
    assert!(!ch.format.y_axis.logarithmic, "a native linear scaling clears the stored log flag");
    assert_eq!(ch.format.y_axis.number_format.as_deref(), Some("0.00%"), "sourceLinked=false is unlinked");
}

#[test]
fn bar_chart_writer_keeps_axis_options_on_their_roles() {
    let mut ch = chart();
    ch.kind = ChartKind::BarClustered;
    ch.format.x_axis.minimum = Some(5.0);
    ch.format.x_axis.reversed = true;
    ch.format.y_axis.maximum = Some(90.0);

    let xml = write(&ch);
    let root = crate::xml::parse(xml.as_bytes()).unwrap();
    let plot = root.path(&["chart", "plotArea"]).expect("plot area");
    let cat = plot.children.iter().find(|a| a.name == "catAx").expect("catAx");
    let val = plot.children.iter().find(|a| a.name == "valAx").expect("valAx");
    assert_eq!(cat.child_val("axPos"), Some("l"), "{xml}");
    assert_eq!(cat.path(&["scaling", "orientation"]).and_then(|o| o.attr("val")), Some("maxMin"), "{xml}");
    assert_eq!(val.path(&["scaling", "max"]).and_then(|m| m.attr("val")), Some("90"), "{xml}");
}

#[test]
fn bar_chart_axis_titles_keep_category_on_x_and_value_on_y() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:layout/><c:barChart><c:barDir val="bar"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:axPos val="l"/><c:title><c:tx><c:rich><a:p><a:r><a:rPr b="1"/><a:t>Categories</a:t></a:r></a:p></c:rich></c:tx></c:title><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:axPos val="b"/><c:title><c:tx><c:rich><a:p><a:r><a:rPr i="1"/><a:t>Values</a:t></a:r></a:p></c:rich></c:tx></c:title><c:crossAx val="1"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#;
    let ch = read(xml);
    assert_eq!(ch.format.text.get("x_axis_title").and_then(|t| t.bold), Some(true), "the left category axis is the x role: {:?}", ch.format.text);
    assert_eq!(ch.format.text.get("y_axis_title").and_then(|t| t.italic), Some(true), "the bottom value axis is the y role: {:?}", ch.format.text);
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
    assert_eq!(shadow.color, Some([0, 0, 0, 255]), "the automatic shadow keeps its default colour");
    let glow = back.format.chart_area.effects.glow.expect("round-tripped glow");
    assert_eq!(glow.color, Some([89, 89, 89, 255]), "the automatic glow keeps its default colour");
}
