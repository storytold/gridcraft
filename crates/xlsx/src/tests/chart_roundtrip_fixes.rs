//! A chart's native DrawingML wins over the GridCraft format extension; the extension is only a
//! fallback for properties the native surface cannot state.

use gridcraft_model::{Anchor, Chart, ChartFormat, ChartKind, ChartTextFormat, Color, LegendPos, Series, Workbook};

const EXT_URI: &str = "{CE01AC23-6FC7-453A-BE98-475249444346}";

/// A minimal chart part with the given title, one series and an optional format extension.
fn chart_xml(title: &str, series: &str, ext_json: Option<&str>) -> String {
    let ext = ext_json
        .map(|json| {
            format!(r#"<c:extLst><c:ext uri="{EXT_URI}"><gc:format xmlns:gc="urn:gridcraft:chart-format:1">{json}</gc:format></c:ext></c:extLst>"#)
        })
        .unwrap_or_default();
    format!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart>{title}<c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>{series}<c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx></c:plotArea></c:chart>{ext}</c:chartSpace>"#
    )
}

/// A chart part whose value axis carries `scaling` natively and the given extension.
fn axis_chart_xml(scaling: &str, ext_json: &str) -> String {
    format!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/>{scaling}<c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx></c:plotArea></c:chart><c:extLst><c:ext uri="{EXT_URI}"><gc:format xmlns:gc="urn:gridcraft:chart-format:1">{ext_json}</gc:format></c:ext></c:extLst></c:chartSpace>"#
    )
}

fn read(xml: &str) -> Chart {
    crate::chart::read_chart(&crate::xml::parse(xml.as_bytes()).expect("chart XML")).expect("chart").0
}

/// A native title whose run states the given text colour.
fn title_with_colour(text: &str, colour: &str) -> String {
    format!(
        r#"<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr/></a:pPr><a:r><a:rPr><a:solidFill><a:srgbClr val="{colour}"/></a:solidFill></a:rPr><a:t>{text}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val="0"/></c:title>"#
    )
}

/// A native title with no text properties at all, so the extension is the only source.
fn plain_title(text: &str) -> String {
    format!(
        r#"<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr/></a:pPr><a:r><a:t>{text}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val="0"/></c:title>"#
    )
}

fn red_series() -> &'static str {
    r#"<c:ser><c:idx val="0"/><c:order val="0"/><c:spPr><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill><a:ln w="25400"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:ln></c:spPr></c:ser>"#
}

fn unstyled_series() -> &'static str {
    r#"<c:ser><c:idx val="0"/><c:order val="0"/></c:ser>"#
}

fn titled_chart() -> Chart {
    Chart {
        id: 1,
        kind: ChartKind::ColumnClustered,
        anchor: Anchor::default(),
        title: Some("Styled".into()),
        series: vec![Series { name: Some("Sales".into()), values: "{1,2,3}".into(), categories: Some("{1,2,3}".into()), ..Default::default() }],
        legend: LegendPos::Bottom,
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
        format: ChartFormat::default(),
    }
}

#[test]
fn title_colour_and_size_are_written_on_the_native_run_and_read_back() {
    let mut ch = titled_chart();
    ch.format
        .text
        .insert("title".into(), ChartTextFormat { size: Some(18.0), bold: Some(true), color: Some([0xFF, 0, 0, 255]), ..Default::default() });
    let xml = crate::chart::write_chart(&Workbook::default(), 0, &ch, "Book1");
    let root = crate::xml::parse(xml.as_bytes()).expect("chart XML");
    let run =
        root.path(&["chart", "title", "tx", "rich", "p", "r", "rPr"]).unwrap_or_else(|| panic!("the title run must carry its own properties: {xml}"));
    assert_eq!(run.attr("sz"), Some("1800"));
    assert_eq!(run.attr("b"), Some("1"));
    assert_eq!(run.path(&["solidFill", "srgbClr"]).and_then(|c| c.attr("val")), Some("FF0000"), "{xml}");

    let back = read(&xml);
    let title = &back.format.text["title"];
    assert_eq!(title.color, Some([0xFF, 0, 0, 255]));
    assert_eq!(title.size, Some(18.0));
    assert_eq!(title.bold, Some(true));
}

#[test]
fn a_native_title_colour_overrides_a_stale_extension_colour() {
    let ext = r#"{"text":{"title":{"color":[255,0,0,255]}}}"#;
    let back = read(&chart_xml(&title_with_colour("Black", "000000"), red_series(), Some(ext)));
    assert_eq!(back.format.text["title"].color, Some([0, 0, 0, 255]), "DrawingML black must win over the extension's red");
}

#[test]
fn a_native_typeface_is_read_from_a_latin_and_round_trips() {
    let title = r#"<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US"><a:latin typeface="Courier New"/></a:rPr><a:t>Styled</a:t></a:r></a:p></c:rich></c:tx></c:title>"#;
    let back = read(&chart_xml(title, unstyled_series(), None));
    assert_eq!(back.format.text.get("title").and_then(|title| title.name.as_deref()), Some("Courier New"));
    let saved = crate::chart::write_chart(&Workbook::default(), 0, &back, "Book1");
    assert!(saved.contains(r#"<a:latin typeface="Courier New"/>"#), "{saved}");
    assert_eq!(read(&saved).format.text.get("title").and_then(|title| title.name.as_deref()), Some("Courier New"));
}

#[test]
fn a_horizontal_bar_maps_its_bottom_value_scale_to_x_axis() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:layout/><c:barChart><c:barDir val="bar"/><c:grouping val="clustered"/><c:varyColors val="0"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:scaling><c:orientation val="maxMin"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling><c:max val="50"/><c:min val="10"/><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="1"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#;
    let back = read(xml);
    assert_eq!(back.kind, ChartKind::BarClustered);
    assert_eq!(back.format.x_axis.minimum, Some(10.0), "the bottom value axis is the x axis");
    assert_eq!(back.format.x_axis.maximum, Some(50.0));
    assert!(back.format.y_axis.reversed, "category reversal lives on the left axis (y)");
    assert!(!back.format.x_axis.reversed);

    let saved = crate::chart::write_chart(&Workbook::default(), 0, &back, "Book1");
    let root = crate::xml::parse(saved.as_bytes()).expect("chart XML");
    let plot = root.path(&["chart", "plotArea"]).expect("plotArea");
    let val = plot.kids("valAx").find(|a| a.child_val("axPos") == Some("b")).expect("bottom value axis");
    assert_eq!(val.path(&["scaling", "min"]).and_then(|v| v.attr("val")), Some("10"), "{saved}");
    assert_eq!(val.path(&["scaling", "max"]).and_then(|v| v.attr("val")), Some("50"), "{saved}");
    let cat = plot.kids("catAx").find(|a| a.child_val("axPos") == Some("l")).expect("left category axis");
    assert_eq!(cat.path(&["scaling", "orientation"]).and_then(|v| v.attr("val")), Some("maxMin"), "{saved}");
    let round = read(&saved);
    assert_eq!(round.format.x_axis.minimum, Some(10.0));
    assert_eq!(round.format.x_axis.maximum, Some(50.0));
    assert!(round.format.y_axis.reversed);
}

#[test]
fn clearing_a_series_fill_override_restores_the_base_colour() {
    let mut ch = titled_chart();
    ch.series[0].color = Some(Color::Rgb(0x0000FF));
    ch.format.series.insert(0, gridcraft_model::ChartSeriesFormat { fill_color: Some([0xFF, 0, 0, 255]), ..Default::default() });
    let xml = crate::chart::write_chart(&Workbook::default(), 0, &ch, "Book1");
    let mut back = read(&xml);
    assert_eq!(back.series[0].color, Some(Color::Rgb(0x0000FF)), "the base colour survives the override round trip");
    assert_eq!(back.format.series[&0].fill_color, Some([0xFF, 0, 0, 255]));

    // Clearing the override must reveal the original blue, not keep the red native fill.
    back.format.series.get_mut(&0).unwrap().fill_color = None;
    let cleared = read(&crate::chart::write_chart(&Workbook::default(), 0, &back, "Book1"));
    assert_eq!(cleared.series[0].color, Some(Color::Rgb(0x0000FF)), "clearing the override restores blue");
    assert!(cleared.format.series.get(&0).and_then(|style| style.fill_color).is_none());

    // A native-only series colour with no stored override is the base colour itself.
    let native = read(&chart_xml(&plain_title("Chart"), red_series(), None));
    assert_eq!(native.series[0].color, Some(Color::Rgb(0xFF0000)));
    assert!(native.format.series.get(&0).and_then(|style| style.fill_color).is_none());
}

#[test]
fn a_native_series_fill_and_line_override_stale_or_empty_extension_entries() {
    let empty = read(&chart_xml(&plain_title("Chart"), red_series(), Some(r#"{"series":{}}"#)));
    assert_eq!(empty.series[0].color, Some(Color::Rgb(0xFF0000)), "the native series is red without an extension entry");

    let stale = r#"{"series":{"0":{"fill_color":[0,0,255,255],"line_color":[0,0,255,255]}}}"#;
    let back = read(&chart_xml(&plain_title("Chart"), red_series(), Some(stale)));
    assert_eq!(back.series[0].color, Some(Color::Rgb(0xFF0000)), "{stale}");
    let style = &back.format.series[&0];
    assert_eq!(style.fill_color, Some([0xFF, 0, 0, 255]), "native series fill must win: {stale}");
    assert_eq!(style.line_color, Some([0xFF, 0, 0, 255]), "native series line must win: {stale}");
}

#[test]
fn absent_native_properties_fall_back_to_the_extension() {
    let ext = r#"{"text":{"title":{"color":[255,0,0,255],"size":20.0}},"series":{"0":{"fill_color":[0,0,255,255]}}}"#;
    let back = read(&chart_xml(&plain_title("Red"), unstyled_series(), Some(ext)));
    assert_eq!(back.format.text["title"].color, Some([0xFF, 0, 0, 255]));
    assert_eq!(back.format.text["title"].size, Some(20.0));
    assert_eq!(back.format.series[&0].fill_color, Some([0, 0, 255, 255]), "with no native spPr the stored fill survives");
}

#[test]
fn native_axis_scale_wins_and_extension_axis_options_remain_the_fallback() {
    let ext = r#"{"y_axis":{"minimum":2.0,"maximum":8.0,"major_unit":2.0,"number_format":"0.0","reversed":true}}"#;
    let scaling = r#"<c:scaling><c:orientation val="minMax"/><c:max val="50"/><c:min val="5"/></c:scaling>"#;
    let back = read(&axis_chart_xml(scaling, ext));
    assert_eq!(back.format.y_axis.minimum, Some(5.0), "native min wins");
    assert_eq!(back.format.y_axis.maximum, Some(50.0), "native max wins");
    assert!(!back.format.y_axis.reversed, "native orientation wins");
    assert_eq!(back.format.y_axis.major_unit, Some(2.0), "no native majorUnit leaves the stored one");
    assert_eq!(back.format.y_axis.number_format.as_deref(), Some("0.0"), "no native numFmt leaves the stored one");
}

#[test]
fn a_restored_explicit_accent_base_is_not_filtered_as_a_generated_accent() {
    let mut ch = titled_chart();
    ch.series = (0..7)
        .map(|i| Series { name: Some(format!("S{i}")), values: "{1,2,3}".into(), categories: Some("{1,2,3}".into()), ..Default::default() })
        .collect();
    // Style 2's seventh series accent would be the generated Theme(4, 0); this one is an explicit
    // untinted accent1 recorded as the base behind a solid fill override.
    ch.series[6].color = Some(Color::Theme(4, 0));
    ch.format.series.insert(6, gridcraft_model::ChartSeriesFormat { fill_color: Some([0xFF, 0, 0, 255]), ..Default::default() });
    let xml = crate::chart::write_chart(&Workbook::default(), 0, &ch, "Book1");
    assert!(xml.contains("base_fill_color"), "the base marker is recorded: {xml}");
    let back = read(&xml);
    assert_eq!(back.series[6].color, Some(Color::Theme(4, 0)), "the restored explicit base colour survives");
    assert_eq!(back.format.series[&6].fill_color, Some([0xFF, 0, 0, 255]), "the override stays active");

    // An automatic accent with no stored base marker is still filtered.
    let generated = read(&chart_xml(
        &plain_title("Chart"),
        r#"<c:ser><c:idx val="6"/><c:order val="6"/><c:spPr><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></c:spPr></c:ser>"#,
        Some(r#"{"series":{"6":{"line_color":[0,0,255,255]}}}"#),
    ));
    assert_eq!(generated.series[0].color, None, "a generated accent without a base marker stays automatic");
}

#[test]
fn an_explicit_native_series_no_fill_is_preserved() {
    let series = r#"<c:ser><c:idx val="0"/><c:order val="0"/><c:spPr><a:noFill/></c:spPr><c:val><c:numRef><c:f>Data!$B$2:$B$3</c:f></c:numRef></c:val></c:ser>"#;
    let chart = read(&chart_xml("", series, None));
    eprintln!("DBG color={:?} format={:?}", chart.series[0].color, chart.format.series.get(&0));
    assert_eq!(
        chart.format.series.get(&0).and_then(|style| style.fill_color),
        Some([0, 0, 0, 0]),
        "a native noFill becomes an explicit transparent override instead of being dropped"
    );
}

#[test]
fn a_stored_smooth_base_survives_an_overriding_native_smooth() {
    let series = r#"<c:ser><c:idx val="0"/><c:order val="0"/><c:smooth val="0"/><c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>2</c:v></c:pt></c:numLit></c:val></c:ser>"#;
    let xml = chart_xml("", series, Some(r#"{"series":{"0":{"smooth":false,"smooth_base":true}}}"#));
    let chart = read(&xml);
    assert_eq!(chart.series[0].smooth, true, "the stored base is restored");
    assert_eq!(chart.format.series.get(&0).and_then(|style| style.smooth), Some(false), "the override stays an override");
}

#[test]
fn an_explicit_native_cap_none_clears_stored_capitals() {
    let title =
        r#"<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr cap="none"/><a:t>Title</a:t></a:r></a:p></c:rich></c:tx></c:title>"#;
    let series = r#"<c:ser><c:idx val="0"/><c:order val="0"/><c:val><c:numLit><c:ptCount val="1"/><c:pt idx="0"><c:v>1</c:v></c:pt></c:numLit></c:val></c:ser>"#;
    let xml = chart_xml(title, series, Some(r#"{"text":{"title":{"caps":true}}}"#));
    let chart = read(&xml);
    assert_eq!(chart.format.text_style("title").caps, Some(false), "cap=\"none\" is an explicit clear, not an absent value");
}

#[test]
fn pattern_theme_colours_resolve_against_the_workbook_theme() {
    let series = r#"<c:ser><c:idx val="0"/><c:order val="0"/><c:spPr><a:pattFill prst="pct5"><a:fgClr><a:schemeClr val="accent1"/></a:fgClr><a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr></a:pattFill></c:spPr><c:val><c:numLit><c:ptCount val="1"/><c:pt idx="0"><c:v>1</c:v></c:pt></c:numLit></c:val></c:ser>"#;
    let xml = chart_xml("", series, None);
    let mut theme = gridcraft_model::Theme::default();
    theme.colors[4] = 0xFF0000;
    let chart = crate::chart::with_pattern_theme(&theme, || read(&xml));
    assert_eq!(chart.format.series.get(&0).and_then(|s| s.pattern.as_ref()).map(|p| p.foreground), Some([255, 0, 0, 255]));
}

#[test]
fn a_luminance_transformed_theme_colour_is_applied() {
    let xml = r#"<a:spPr xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:ln><a:solidFill><a:schemeClr val="tx1"><a:lumMod val="25000"/><a:lumOff val="75000"/></a:schemeClr></a:solidFill></a:ln></a:spPr>"#;
    let surface = crate::chart::read_surface(Some(&crate::xml::parse(xml.as_bytes()).unwrap()));
    assert_eq!(surface.border, Some([191, 191, 191, 255]), "tx1 at 25% luminance plus 75% offset is light grey");
}
