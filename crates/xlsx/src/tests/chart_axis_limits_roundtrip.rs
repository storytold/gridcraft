//! Issue #5479: fixed value-axis limits (`c:scaling` `c:min`/`c:max`), `c:majorUnit`/`c:minorUnit`,
//! axis `c:numFmt`, and series `c:marker` (`c:symbol`/`c:size`) read, write and round-trip.

use std::io::Read as _;
use std::sync::Arc;

use gridcraft_core::{CellRef, Value};
use gridcraft_model::{Anchor, Chart, ChartAxis, ChartKind, Color, LegendPos, Marker, MarkerSymbol, Series, Sheet, Workbook};

use crate::chart::{read_chart, write_chart};
use crate::xml::parse;

const NS: &str =
    r#"xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;

fn chart_xml_from_xlsx(bytes: &[u8]) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name("xl/charts/chart1.xml").unwrap().read_to_string(&mut s).unwrap();
    s
}

/// Exact openpyxl scatter chart structure from issue #5479: fixed x/y min/max, majorUnit,
/// axis number formats (`0` / `0.00` with `sourceLinked="0"`), and diamond markers of size 10.
#[test]
fn openpyxl_scatter_axis_limits_numfmt_and_marker_roundtrip() {
    let chart = format!(
        r#"<c:chartSpace {NS}><c:style val="13"/><c:chart>
<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Axis limits test</a:t></a:r></a:p></c:rich></c:tx><c:overlay val="0"/></c:title>
<c:plotArea><c:layout/>
<c:scatterChart>
  <c:scatterStyle val="lineMarker"/>
  <c:ser>
    <c:idx val="0"/><c:order val="0"/>
    <c:tx><c:v>y</c:v></c:tx>
    <c:marker><c:symbol val="diamond"/><c:size val="10"/></c:marker>
    <c:xVal><c:numRef><c:f>Data!$A$2:$A$7</c:f></c:numRef></c:xVal>
    <c:yVal><c:numRef><c:f>Data!$B$2:$B$7</c:f></c:numRef></c:yVal>
    <c:smooth val="0"/>
  </c:ser>
  <c:axId val="10"/><c:axId val="20"/>
</c:scatterChart>
<c:valAx>
  <c:axId val="10"/>
  <c:scaling><c:orientation val="minMax"/><c:max val="760"/><c:min val="590"/></c:scaling>
  <c:delete val="0"/><c:axPos val="b"/>
  <c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>x</a:t></a:r></a:p></c:rich></c:tx></c:title>
  <c:numFmt formatCode="0" sourceLinked="0"/>
  <c:crossAx val="20"/><c:majorUnit val="10"/>
</c:valAx>
<c:valAx>
  <c:axId val="20"/>
  <c:scaling><c:orientation val="minMax"/><c:max val="0.6"/><c:min val="0.25"/></c:scaling>
  <c:delete val="0"/><c:axPos val="l"/>
  <c:majorGridlines/>
  <c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>y</a:t></a:r></a:p></c:rich></c:tx></c:title>
  <c:numFmt formatCode="0.00" sourceLinked="0"/>
  <c:crossAx val="10"/><c:majorUnit val="0.05"/>
</c:valAx>
</c:plotArea>
<c:legend><c:legendPos val="r"/><c:overlay val="0"/></c:legend>
</c:chart></c:chartSpace>"#
    );
    let drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><xdr:oneCellAnchor><xdr:from><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="4572000" cy="2743200"/><xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Chart 1"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#;
    let rel = |kind: &str, target: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/></Relationships>"#
        )
    };
    let srels = rel("drawing", "../drawings/drawing1.xml");
    let drels = rel("chart", "../charts/chart1.xml");
    let rows = [(600, 0.40), (630, 0.49), (660, 0.57), (690, 0.56), (720, 0.53), (750, 0.48)];
    let mut body =
        String::from(r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>x</t></is></c><c r="B1" t="inlineStr"><is><t>y</t></is></c></row>"#);
    for (i, (x, y)) in rows.iter().enumerate() {
        let r = i + 2;
        body.push_str(&format!(r#"<row r="{r}"><c r="A{r}"><v>{x}</v></c><c r="B{r}"><v>{y}</v></c></row>"#));
    }
    body.push_str(r#"</sheetData><drawing r:id="rId1"/>"#);
    let parts = [
        ("xl/worksheets/_rels/sheet1.xml.rels", srels.as_str()),
        ("xl/drawings/drawing1.xml", drawing),
        ("xl/drawings/_rels/drawing1.xml.rels", drels.as_str()),
        ("xl/charts/chart1.xml", chart.as_str()),
    ];
    let (mut wb, _) = crate::read_xlsx(&super::minimal(&body, &parts, "", "")).unwrap();

    let ch = &wb.sheets[0].charts[0];
    assert_eq!(ch.kind, ChartKind::ScatterLines);
    assert_eq!(
        ch.x_axis,
        ChartAxis { min: Some(590.0), max: Some(760.0), major_unit: Some(10.0), minor_unit: None, num_fmt: Some("0".into()), ..ChartAxis::default() }
    );
    assert_eq!(
        ch.y_axis,
        ChartAxis {
            min: Some(0.25),
            max: Some(0.60),
            major_unit: Some(0.05),
            minor_unit: None,
            num_fmt: Some("0.00".into()),
            ..ChartAxis::default()
        }
    );
    assert_eq!(ch.series[0].marker, Marker { symbol: Some(MarkerSymbol::Diamond), size: Some(10) });

    // Mutate title slightly so passthrough rewrites the chart part from the model, verifying
    // our writer emits schema-ordered XML and round-trips every axis and marker field.
    Arc::make_mut(&mut wb.sheets[0]).charts[0].title = Some("Axis limits round-trip".into());
    let saved = crate::write_xlsx(&wb).unwrap();
    let xml = chart_xml_from_xlsx(&saved);
    assert!(xml.contains(r#"<c:scaling><c:orientation val="minMax"/><c:max val="760"/><c:min val="590"/></c:scaling>"#), "{xml}");
    assert!(xml.contains(r#"<c:scaling><c:orientation val="minMax"/><c:max val="0.6"/><c:min val="0.25"/></c:scaling>"#), "{xml}");
    assert!(xml.contains(r#"<c:numFmt formatCode="0" sourceLinked="0"/>"#), "{xml}");
    assert!(xml.contains(r#"<c:numFmt formatCode="0.00" sourceLinked="0"/>"#), "{xml}");
    assert!(xml.contains(r#"<c:crossBetween val="between"/><c:majorUnit val="10"/></c:valAx>"#), "{xml}");
    assert!(xml.contains(r#"<c:crossBetween val="between"/><c:majorUnit val="0.05"/></c:valAx>"#), "{xml}");
    assert!(xml.contains(r#"<c:marker><c:symbol val="diamond"/><c:size val="10"/></c:marker>"#), "{xml}");
    let marker_pos = xml.find("<c:marker>").unwrap();
    let xval_pos = xml.find("<c:xVal>").unwrap();
    assert!(marker_pos < xval_pos, "c:marker must precede c:xVal in CT_ScatterSer: {xml}");

    let (reopened, _) = crate::read_xlsx(&saved).unwrap();
    let back = &reopened.sheets[0].charts[0];
    assert_eq!(back.kind, ChartKind::ScatterLines);
    assert_eq!(back.x_axis, wb.sheets[0].charts[0].x_axis);
    assert_eq!(back.y_axis, wb.sheets[0].charts[0].y_axis);
    assert_eq!(back.series[0].marker, wb.sheets[0].charts[0].series[0].marker);
}

#[test]
fn axis_scaling_numfmt_and_minor_unit_roundtrip_on_combo_and_cartesian_charts() {
    let mut wb = Workbook::default();
    let mut sh = Sheet::new("Data");
    for (r, (cat, a, b)) in [("Jan", 10.0, 0.2), ("Feb", 25.0, 0.5), ("Mar", 40.0, 0.8)].iter().enumerate() {
        let row = (r + 1) as u32;
        sh.set_value(CellRef::new(row, 0), Value::text(*cat));
        sh.set_value(CellRef::new(row, 1), Value::Number(*a));
        sh.set_value(CellRef::new(row, 2), Value::Number(*b));
    }
    let combo = Chart {
        id: 1,
        kind: ChartKind::Combo,
        anchor: Anchor { cell: CellRef::new(0, 4), width: 480.0, height: 300.0, ..Anchor::default() },
        title: Some("Combo".into()),
        series: vec![
            Series {
                name: Some("Primary".into()),
                categories: Some("Data!$A$2:$A$4".into()),
                values: "Data!$B$2:$B$4".into(),
                kind: Some(ChartKind::ColumnClustered),
                ..Series::default()
            },
            Series {
                name: Some("Secondary".into()),
                categories: Some("Data!$A$2:$A$4".into()),
                values: "Data!$C$2:$C$4".into(),
                secondary: true,
                kind: Some(ChartKind::LineMarkers),
                marker: Marker { symbol: Some(MarkerSymbol::Triangle), size: Some(8) },
                ..Series::default()
            },
        ],
        legend: LegendPos::Bottom,
        data_labels: false,
        data_table: None,
        gridlines: true,
        style: 2,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: None,
        y_title: None,
        x_axis: ChartAxis { num_fmt: Some("mmm".into()), ..ChartAxis::default() },
        x2_axis: ChartAxis::default(),
        show_x2_axis: false,
        y_axis: ChartAxis {
            min: Some(5.0),
            max: Some(50.0),
            major_unit: Some(5.0),
            minor_unit: Some(1.0),
            num_fmt: Some("#,##0".into()),
            ..ChartAxis::default()
        },
        y2_axis: ChartAxis {
            min: Some(0.0),
            max: Some(1.0),
            major_unit: Some(0.25),
            minor_unit: Some(0.05),
            num_fmt: Some("0%".into()),
            ..ChartAxis::default()
        },
        source: None,
        by_rows: false,
        pivot: None,
    };
    sh.charts.push(combo.clone());
    wb.sheets = vec![Arc::new(sh)];

    let saved = crate::write_xlsx(&wb).unwrap();
    let xml = chart_xml_from_xlsx(&saved);
    assert!(xml.contains(r#"<c:majorUnit val="5"/><c:minorUnit val="1"/></c:valAx>"#), "{xml}");
    assert!(xml.contains(r#"<c:majorUnit val="0.25"/><c:minorUnit val="0.05"/></c:valAx>"#), "{xml}");

    let (reopened, _) = crate::read_xlsx(&saved).unwrap();
    let back = &reopened.sheets[0].charts[0];
    assert_eq!(back.x_axis, combo.x_axis);
    assert_eq!(back.y_axis, combo.y_axis);
    assert_eq!(back.y2_axis, combo.y2_axis);
    assert_eq!(back.series[1].marker, Marker { symbol: Some(MarkerSymbol::Triangle), size: Some(8) });
}

#[test]
fn axis_numfmt_handles_source_linked_combinations() {
    let read_y = |num_fmt_xml: &str| {
        let xml = format!(
            r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:lineChart><c:grouping val="standard"/><c:ser><c:idx val="0"/><c:order val="0"/><c:val><c:numRef><c:f>Data!$A$1:$A$3</c:f></c:numRef></c:val></c:ser><c:axId val="1"/><c:axId val="2"/></c:lineChart>
<c:catAx><c:axId val="1"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx>
<c:valAx><c:axId val="2"/><c:axPos val="l"/>{num_fmt_xml}<c:crossAx val="1"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
        );
        read_chart(&parse(xml.as_bytes()).unwrap()).unwrap().0.y_axis.num_fmt
    };
    assert_eq!(read_y(r#"<c:numFmt formatCode="0.00" sourceLinked="0"/>"#).as_deref(), Some("0.00"));
    assert_eq!(read_y(r#"<c:numFmt formatCode="0.00"/>"#).as_deref(), Some("0.00"));
    assert_eq!(read_y(r#"<c:numFmt formatCode="General" sourceLinked="0"/>"#).as_deref(), Some("General"));
    assert_eq!(read_y(r#"<c:numFmt formatCode="General" sourceLinked="1"/>"#), None);
    assert_eq!(read_y(r#"<c:numFmt formatCode="0.00" sourceLinked="1"/>"#), None);
    assert_eq!(read_y(r#"<c:numFmt formatCode="General"/>"#), None);
}

#[test]
fn marker_symbols_and_sizes_roundtrip_across_scatter_and_line_charts() {
    let all_symbols = [
        MarkerSymbol::Auto,
        MarkerSymbol::Circle,
        MarkerSymbol::Dash,
        MarkerSymbol::Diamond,
        MarkerSymbol::Dot,
        MarkerSymbol::None,
        MarkerSymbol::Plus,
        MarkerSymbol::Square,
        MarkerSymbol::Star,
        MarkerSymbol::Triangle,
        MarkerSymbol::X,
    ];
    let wb = Workbook::default();
    for (i, &sym) in all_symbols.iter().enumerate() {
        let sz = Some((2 + (i * 5) as u8).min(72));
        let marker = Marker { symbol: Some(sym), size: sz };
        for kind in [ChartKind::Scatter, ChartKind::ScatterLines] {
            let ch = Chart {
                id: 1,
                kind,
                anchor: Anchor::default(),
                title: None,
                series: vec![Series {
                    categories: Some("Sheet1!$A$2:$A$5".into()),
                    values: "Sheet1!$B$2:$B$5".into(),
                    color: Some(Color::Rgb(0x336699)),
                    marker,
                    ..Series::default()
                }],
                legend: LegendPos::Bottom,
                data_labels: false,
                data_table: None,
                gridlines: true,
                style: 2,
                hole_size: 75,
                first_slice_angle: 0,
                x_title: None,
                y_title: None,
                x_axis: ChartAxis::default(),
                x2_axis: ChartAxis::default(),
                show_x2_axis: false,
                y_axis: ChartAxis::default(),
                y2_axis: ChartAxis::default(),
                source: None,
                by_rows: false,
                pivot: None,
            };
            let xml = write_chart(&wb, 0, &ch, "Book1");
            let back = read_chart(&parse(xml.as_bytes()).unwrap()).unwrap().0;
            assert_eq!(back.kind, kind, "{sym:?}");
            assert_eq!(back.series[0].marker, marker, "{kind:?} {sym:?}: {xml}");
            assert_eq!(back.series[0].color, Some(Color::Rgb(0x336699)), "{kind:?} {sym:?}");
        }
    }

    // Scatter with scatterStyle="line" (and no explicit c:marker) hides markers and round-trips.
    let xml = format!(
        r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:scatterChart><c:scatterStyle val="line"/><c:ser><c:idx val="0"/><c:order val="0"/>
<c:xVal><c:numRef><c:f>Data!$A$1:$A$3</c:f></c:numRef></c:xVal>
<c:yVal><c:numRef><c:f>Data!$B$1:$B$3</c:f></c:numRef></c:yVal>
</c:ser><c:axId val="1"/><c:axId val="2"/></c:scatterChart>
<c:valAx><c:axId val="1"/><c:axPos val="b"/><c:crossAx val="2"/></c:valAx>
<c:valAx><c:axId val="2"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let ch = read_chart(&parse(xml.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(ch.kind, ChartKind::ScatterLines);
    assert_eq!(ch.series[0].marker, Marker { symbol: Some(MarkerSymbol::None), size: None });
    let saved = write_chart(&wb, 0, &ch, "Book1");
    let back = read_chart(&parse(saved.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(back.series[0].marker, Marker { symbol: Some(MarkerSymbol::None), size: None });

    // A markerless Line series with only `size` set keeps `<c:symbol val="none"/>` so it stays
    // `ChartKind::Line` on round-trip rather than turning into `LineMarkers`.
    let line_with_size = Chart {
        id: 1,
        kind: ChartKind::Line,
        anchor: Anchor::default(),
        title: None,
        series: vec![Series { values: "Sheet1!$B$2:$B$5".into(), marker: Marker { symbol: None, size: Some(10) }, ..Series::default() }],
        legend: LegendPos::Bottom,
        data_labels: false,
        data_table: None,
        gridlines: true,
        style: 2,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: None,
        y_title: None,
        x_axis: ChartAxis::default(),
        x2_axis: ChartAxis::default(),
        show_x2_axis: false,
        y_axis: ChartAxis::default(),
        y2_axis: ChartAxis::default(),
        source: None,
        by_rows: false,
        pivot: None,
    };
    let line_xml = write_chart(&wb, 0, &line_with_size, "Book1");
    assert!(line_xml.contains(r#"<c:marker><c:symbol val="none"/><c:size val="10"/></c:marker>"#), "{line_xml}");
    let line_back = read_chart(&parse(line_xml.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(line_back.kind, ChartKind::Line, "{line_xml}");
    assert_eq!(line_back.series[0].marker, Marker { symbol: Some(MarkerSymbol::None), size: Some(10) });

    // An out-of-range marker size (< 2) with no symbol does not emit an empty `<c:marker/>`.
    let mut bad_size = line_with_size;
    bad_size.kind = ChartKind::ScatterLines;
    bad_size.series[0].marker = Marker { symbol: None, size: Some(1) };
    let bad_xml = write_chart(&wb, 0, &bad_size, "Book1");
    assert!(!bad_xml.contains("<c:marker>"), "must not emit empty c:marker: {bad_xml}");
}

#[test]
fn chart_json_omits_default_axis_and_marker_fields_and_reads_legacy_json() {
    let ch = Chart {
        id: 1,
        kind: ChartKind::ScatterLines,
        anchor: Anchor::default(),
        title: None,
        series: vec![Series { values: "Data!$B$2:$B$5".into(), ..Series::default() }],
        legend: LegendPos::Bottom,
        data_labels: false,
        data_table: None,
        gridlines: true,
        style: 2,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: None,
        y_title: None,
        x_axis: ChartAxis::default(),
        x2_axis: ChartAxis::default(),
        show_x2_axis: false,
        y_axis: ChartAxis::default(),
        y2_axis: ChartAxis::default(),
        source: None,
        by_rows: false,
        pivot: None,
    };
    let json = serde_json::to_value(&ch).unwrap();
    let obj = json.as_object().unwrap();
    assert!(
        !obj.contains_key("x_axis")
            && !obj.contains_key("x2_axis")
            && !obj.contains_key("show_x2_axis")
            && !obj.contains_key("y_axis")
            && !obj.contains_key("y2_axis"),
        "{json}"
    );
    assert!(!obj["series"][0].as_object().unwrap().contains_key("marker"), "{json}");
    let back: Chart = serde_json::from_value(json).unwrap();
    assert_eq!(back, ch);
}

#[test]
fn dual_axis_hidden_primary_scatter_y2_and_inverted_bounds_are_handled_cleanly() {
    // Hidden primary valAx (min=10, max=50) must not be overwritten by shown secondary valAx (0..1).
    let hidden_primary = format!(
        r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>
  <c:ser><c:idx val="0"/><c:order val="0"/><c:val><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:val></c:ser>
  <c:axId val="1"/><c:axId val="2"/>
</c:barChart>
<c:lineChart><c:grouping val="standard"/>
  <c:ser><c:idx val="1"/><c:order val="1"/><c:val><c:numRef><c:f>Data!$C$2:$C$4</c:f></c:numRef></c:val></c:ser>
  <c:axId val="3"/><c:axId val="4"/>
</c:lineChart>
<c:catAx><c:axId val="1"/><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx>
<c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/><c:max val="50"/><c:min val="10"/></c:scaling><c:delete val="1"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>
<c:catAx><c:axId val="3"/><c:delete val="1"/><c:axPos val="t"/><c:crossAx val="4"/></c:catAx>
<c:valAx><c:axId val="4"/><c:scaling><c:orientation val="minMax"/><c:max val="1"/><c:min val="0"/></c:scaling><c:delete val="0"/><c:axPos val="r"/><c:crossAx val="3"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let ch = read_chart(&parse(hidden_primary.as_bytes()).unwrap()).unwrap().0;
    assert_eq!((ch.y_axis.min, ch.y_axis.max), (Some(10.0), Some(50.0)));
    assert_eq!((ch.y2_axis.min, ch.y2_axis.max), (Some(0.0), Some(1.0)));

    // Scatter chart with shown secondary top X2 (100..200) and right Y2 (0..5): y2_axis must read Y2, not X2.
    let scatter_sec = format!(
        r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:scatterChart><c:scatterStyle val="lineMarker"/>
  <c:ser><c:idx val="0"/><c:order val="0"/><c:xVal><c:numRef><c:f>Data!$A$2:$A$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:yVal></c:ser>
  <c:axId val="1"/><c:axId val="2"/>
</c:scatterChart>
<c:scatterChart><c:scatterStyle val="lineMarker"/>
  <c:ser><c:idx val="1"/><c:order val="1"/><c:xVal><c:numRef><c:f>Data!$A$2:$A$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>Data!$C$2:$C$4</c:f></c:numRef></c:yVal></c:ser>
  <c:axId val="3"/><c:axId val="4"/>
</c:scatterChart>
<c:valAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/><c:max val="10"/><c:min val="0"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:valAx>
<c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/><c:max val="20"/><c:min val="0"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>
<c:valAx><c:axId val="3"/><c:scaling><c:orientation val="minMax"/><c:max val="200"/><c:min val="100"/></c:scaling><c:delete val="0"/><c:axPos val="t"/><c:crossAx val="4"/></c:valAx>
<c:valAx><c:axId val="4"/><c:scaling><c:orientation val="minMax"/><c:max val="5"/><c:min val="0"/></c:scaling><c:delete val="0"/><c:axPos val="r"/><c:crossAx val="3"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let sc = read_chart(&parse(scatter_sec.as_bytes()).unwrap()).unwrap().0;
    assert_eq!((sc.x2_axis.min, sc.x2_axis.max), (Some(100.0), Some(200.0)));
    assert_eq!((sc.y2_axis.min, sc.y2_axis.max), (Some(0.0), Some(5.0)));

    // Inverted (`min >= max`) bounds are omitted when writing OOXML instead of emitting invalid scaling.
    let wb = Workbook::default();
    for (min, max) in [(100.0, 20.0), (50.0, 50.0)] {
        let mut bad = sc.clone();
        bad.y_axis = ChartAxis { min: Some(min), max: Some(max), major_unit: Some(10.0), ..ChartAxis::default() };
        bad.x_axis = ChartAxis::default();
        bad.x2_axis = ChartAxis::default();
        bad.y2_axis = ChartAxis::default();
        let xml = write_chart(&wb, 0, &bad, "Book1");
        assert!(!xml.contains("<c:min ") && !xml.contains("<c:max "), "inverted/equal bounds must be omitted: {xml}");
    }

    // Promoted secondary-only series write y2_axis onto the lone value axis, not y_axis.
    let promoted = Chart {
        id: 1,
        kind: ChartKind::Line,
        anchor: Anchor::default(),
        title: None,
        series: vec![Series { values: "Data!$B$2:$B$4".into(), secondary: true, ..Series::default() }],
        legend: LegendPos::Bottom,
        data_labels: false,
        data_table: None,
        gridlines: true,
        style: 2,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: None,
        y_title: None,
        x_axis: ChartAxis::default(),
        x2_axis: ChartAxis::default(),
        show_x2_axis: false,
        y_axis: ChartAxis {
            min: Some(0.0),
            max: Some(10.0),
            major_unit: Some(5.0),
            minor_unit: None,
            num_fmt: Some("0".into()),
            ..ChartAxis::default()
        },
        y2_axis: ChartAxis {
            min: Some(100.0),
            max: Some(200.0),
            major_unit: Some(50.0),
            minor_unit: None,
            num_fmt: Some("0.0".into()),
            ..ChartAxis::default()
        },
        source: None,
        by_rows: false,
        pivot: None,
    };
    let prom_xml = write_chart(&wb, 0, &promoted, "Book1");
    let prom_back = read_chart(&parse(prom_xml.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(prom_back.y_axis, promoted.y2_axis, "{prom_xml}");
}

#[test]
fn chartex_box_whisker_reads_and_roundtrips_val_scaling_and_numfmt() {
    let xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex">
<cx:chart><cx:plotArea><cx:plotAreaRegion>
  <cx:series layoutId="boxWhisker"><cx:dataId val="0"/></cx:series>
</cx:plotAreaRegion>
<cx:axis id="0"><cx:catScaling gapWidth="1"/><cx:tickLabels/></cx:axis>
<cx:axis id="1"><cx:valScaling max="30" min="20" majorUnit="5" minorUnit="1"/><cx:tickLabels/><cx:numFmt formatCode="0.0" sourceLinked="0"/></cx:axis>
</cx:plotArea></cx:chart></cx:chartSpace>"#;
    let ch = crate::chartex::read_chartex(&parse(xml.as_bytes()).unwrap()).unwrap();
    assert_eq!(ch.kind, ChartKind::BoxWhisker);
    assert_eq!(
        ch.y_axis,
        ChartAxis {
            min: Some(20.0),
            max: Some(30.0),
            major_unit: Some(5.0),
            minor_unit: Some(1.0),
            num_fmt: Some("0.0".into()),
            ..ChartAxis::default()
        }
    );

    // "auto" attributes and sourceLinked="1" stay unset.
    let auto_xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex">
<cx:chart><cx:plotArea><cx:plotAreaRegion>
  <cx:series layoutId="boxWhisker"><cx:dataId val="0"/></cx:series>
</cx:plotAreaRegion>
<cx:axis id="1"><cx:valScaling max="auto" min="auto" majorUnit="auto" minorUnit="0"/><cx:tickLabels/><cx:numFmt formatCode="0.0" sourceLinked="1"/></cx:axis>
</cx:plotArea></cx:chart></cx:chartSpace>"#;
    let auto_ch = crate::chartex::read_chartex(&parse(auto_xml.as_bytes()).unwrap()).unwrap();
    assert_eq!(auto_ch.y_axis, ChartAxis::default());

    // Non-BoxWhisker chartex (e.g. Waterfall) keeps y_axis defaulted.
    let wf_xml = r#"<cx:chartSpace xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex">
<cx:chart><cx:plotArea><cx:plotAreaRegion>
  <cx:series layoutId="waterfall"><cx:dataId val="0"/></cx:series>
</cx:plotAreaRegion>
<cx:axis id="1"><cx:valScaling max="30" min="20"/><cx:tickLabels/><cx:numFmt formatCode="0.0" sourceLinked="0"/></cx:axis>
</cx:plotArea></cx:chart></cx:chartSpace>"#;
    let wf_ch = crate::chartex::read_chartex(&parse(wf_xml.as_bytes()).unwrap()).unwrap();
    assert_eq!(wf_ch.y_axis, ChartAxis::default());

    // Full XLSX write + reopen round-trip for BoxWhisker y_axis.
    let mut wb = Workbook::default();
    let mut sh = Sheet::new("Data");
    for (r, v) in [21.0, 24.0, 27.0, 29.0].iter().enumerate() {
        sh.set_value(CellRef::new((r + 1) as u32, 0), Value::Number(*v));
    }
    let mut bw = ch;
    bw.id = 1;
    bw.anchor = Anchor { cell: CellRef::new(0, 2), width: 420.0, height: 280.0, ..Anchor::default() };
    bw.series = vec![Series { name: Some("Dist".into()), values: "Data!$A$2:$A$5".into(), ..Series::default() }];
    sh.charts.push(bw.clone());
    wb.sheets = vec![Arc::new(sh)];
    let saved = crate::write_xlsx(&wb).unwrap();
    let (reopened, _) = crate::read_xlsx(&saved).unwrap();
    assert_eq!(reopened.sheets[0].charts[0].y_axis, bw.y_axis);
}

#[test]
fn cross_model_review_xlsx_x2_axis_same_axpos_stock_dateax_picture_chartex() {
    let wb = Workbook::default();

    // A1: Dual-axis scatter x2_axis round-trips through write_chart / read_chart.
    let dual_sc = Chart {
        id: 1,
        kind: ChartKind::Scatter,
        anchor: Anchor::default(),
        title: None,
        series: vec![
            Series { categories: Some("Data!$A$2:$A$4".into()), values: "Data!$B$2:$B$4".into(), ..Series::default() },
            Series { categories: Some("Data!$C$2:$C$4".into()), values: "Data!$D$2:$D$4".into(), secondary: true, ..Series::default() },
        ],
        legend: LegendPos::Bottom,
        data_labels: false,
        data_table: None,
        gridlines: true,
        style: 2,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: None,
        y_title: None,
        x_axis: ChartAxis {
            min: Some(0.0),
            max: Some(10.0),
            major_unit: Some(2.0),
            minor_unit: None,
            num_fmt: Some("0".into()),
            ..ChartAxis::default()
        },
        x2_axis: ChartAxis {
            min: Some(100.0),
            max: Some(200.0),
            major_unit: Some(25.0),
            minor_unit: None,
            num_fmt: Some("0.0".into()),
            ..ChartAxis::default()
        },
        show_x2_axis: true,
        y_axis: ChartAxis {
            min: Some(0.0),
            max: Some(20.0),
            major_unit: Some(5.0),
            minor_unit: None,
            num_fmt: Some("0".into()),
            ..ChartAxis::default()
        },
        y2_axis: ChartAxis {
            min: Some(0.0),
            max: Some(1.0),
            major_unit: Some(0.25),
            minor_unit: None,
            num_fmt: Some("0%".into()),
            ..ChartAxis::default()
        },
        source: None,
        by_rows: false,
        pivot: None,
    };
    let dual_xml = write_chart(&wb, 0, &dual_sc, "Book1");
    let dual_back = read_chart(&parse(dual_xml.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(dual_back.x_axis, dual_sc.x_axis);
    assert_eq!(dual_back.x2_axis, dual_sc.x2_axis, "{dual_xml}");
    assert_eq!(dual_back.y_axis, dual_sc.y_axis);
    assert_eq!(dual_back.y2_axis, dual_sc.y2_axis);

    // A2: Scatter with both valAx having axPos="l" binds distinct axes to x_axis and y_axis.
    let same_pos = format!(
        r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:scatterChart><c:scatterStyle val="lineMarker"/>
  <c:ser><c:idx val="0"/><c:order val="0"/><c:xVal><c:numRef><c:f>Data!$A$2:$A$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:yVal></c:ser>
  <c:axId val="10"/><c:axId val="20"/>
</c:scatterChart>
<c:valAx><c:axId val="10"/><c:scaling><c:orientation val="minMax"/><c:max val="760"/><c:min val="590"/></c:scaling><c:axPos val="l"/><c:crossAx val="20"/></c:valAx>
<c:valAx><c:axId val="20"/><c:scaling><c:orientation val="minMax"/><c:max val="0.6"/><c:min val="0.25"/></c:scaling><c:axPos val="l"/><c:crossAx val="10"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let sp = read_chart(&parse(same_pos.as_bytes()).unwrap()).unwrap().0;
    assert_eq!((sp.x_axis.min, sp.x_axis.max), (Some(590.0), Some(760.0)));
    assert_eq!((sp.y_axis.min, sp.y_axis.max), (Some(0.25), Some(0.6)));

    // Primary same-axPos="l" pair with a shown secondary top valAx must not steal secondary valAx 3 for x_axis.
    let same_pos_with_sec = format!(
        r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:scatterChart><c:scatterStyle val="lineMarker"/>
  <c:ser><c:idx val="0"/><c:order val="0"/><c:xVal><c:numRef><c:f>Data!$A$2:$A$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:yVal></c:ser>
  <c:axId val="1"/><c:axId val="2"/>
</c:scatterChart>
<c:scatterChart><c:scatterStyle val="lineMarker"/>
  <c:ser><c:idx val="1"/><c:order val="1"/><c:xVal><c:numRef><c:f>Data!$C$2:$C$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>Data!$D$2:$D$4</c:f></c:numRef></c:yVal></c:ser>
  <c:axId val="3"/><c:axId val="4"/>
</c:scatterChart>
<c:valAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/><c:max val="10"/><c:min val="0"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="2"/></c:valAx>
<c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/><c:max val="20"/><c:min val="0"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>
<c:valAx><c:axId val="3"/><c:scaling><c:orientation val="minMax"/><c:max val="200"/><c:min val="100"/></c:scaling><c:delete val="0"/><c:axPos val="t"/><c:crossAx val="4"/></c:valAx>
<c:valAx><c:axId val="4"/><c:scaling><c:orientation val="minMax"/><c:max val="5"/><c:min val="0"/></c:scaling><c:delete val="0"/><c:axPos val="r"/><c:crossAx val="3"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let sps = read_chart(&parse(same_pos_with_sec.as_bytes()).unwrap()).unwrap().0;
    assert_eq!((sps.x_axis.min, sps.x_axis.max), (Some(0.0), Some(10.0)));
    assert_eq!((sps.y_axis.min, sps.y_axis.max), (Some(0.0), Some(20.0)));
    assert_eq!((sps.x2_axis.min, sps.x2_axis.max), (Some(100.0), Some(200.0)));
    assert_eq!((sps.y2_axis.min, sps.y2_axis.max), (Some(0.0), Some(5.0)));

    // A12: Stock chart preserves explicit series marker on export/re-import.
    let mut stock = dual_sc.clone();
    stock.kind = ChartKind::Stock;
    stock.x_axis = ChartAxis::default();
    stock.x2_axis = ChartAxis::default();
    stock.y_axis = ChartAxis::default();
    stock.y2_axis = ChartAxis::default();
    stock.series = vec![
        Series { values: "Data!$B$2:$B$4".into(), ..Series::default() },
        Series { values: "Data!$C$2:$C$4".into(), ..Series::default() },
        Series { values: "Data!$D$2:$D$4".into(), marker: Marker { symbol: Some(MarkerSymbol::Diamond), size: Some(8) }, ..Series::default() },
    ];
    let stock_xml = write_chart(&wb, 0, &stock, "Book1");
    let stock_back = read_chart(&parse(stock_xml.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(stock_back.series[2].marker, Marker { symbol: Some(MarkerSymbol::Diamond), size: Some(8) }, "{stock_xml}");

    // A13: dateAx scaling/units round-trip via <c:dateAx> (valid CT_DateAx without lblAlgn).
    let date_xml = format!(
        r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:lineChart><c:grouping val="standard"/>
  <c:ser><c:idx val="0"/><c:order val="0"/><c:cat><c:numRef><c:f>Data!$A$2:$A$4</c:f></c:numRef></c:cat><c:val><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:val></c:ser>
  <c:axId val="1"/><c:axId val="2"/>
</c:lineChart>
<c:dateAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/><c:max val="45658"/><c:min val="45292"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:numFmt formatCode="yyyy-mm" sourceLinked="0"/><c:crossAx val="2"/><c:majorUnit val="30"/><c:minorUnit val="7"/></c:dateAx>
<c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let date_ch = read_chart(&parse(date_xml.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(
        date_ch.x_axis,
        ChartAxis {
            min: Some(45292.0),
            max: Some(45658.0),
            major_unit: Some(30.0),
            minor_unit: Some(7.0),
            num_fmt: Some("yyyy-mm".into()),
            date_axis: true,
            ..ChartAxis::default()
        }
    );
    let date_out = write_chart(&wb, 0, &date_ch, "Book1");
    assert!(date_out.contains("<c:dateAx>") && date_out.contains("</c:dateAx>") && !date_out.contains("<c:lblAlgn"), "{date_out}");
    let date_back = read_chart(&parse(date_out.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(date_back.x_axis, date_ch.x_axis);

    // A16: Unsupported picture marker degrades cleanly instead of exporting broken symbol="picture".
    let pic_xml = format!(
        r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:scatterChart><c:scatterStyle val="marker"/>
  <c:ser><c:idx val="0"/><c:order val="0"/><c:marker><c:symbol val="picture"/><c:size val="8"/></c:marker><c:xVal><c:numRef><c:f>Data!$A$2:$A$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:yVal></c:ser>
  <c:axId val="1"/><c:axId val="2"/>
</c:scatterChart>
<c:valAx><c:axId val="1"/><c:axPos val="b"/><c:crossAx val="2"/></c:valAx>
<c:valAx><c:axId val="2"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let pic_ch = read_chart(&parse(pic_xml.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(pic_ch.series[0].marker.symbol, None);
    let pic_out = write_chart(&wb, 0, &pic_ch, "Book1");
    assert!(!pic_out.contains(r#"val="picture""#), "{pic_out}");

    // O5: Non-BoxWhisker ChartEx (Waterfall) writes bare <cx:valScaling/> symmetric with read/render.
    let mut wf = dual_sc.clone();
    wf.kind = ChartKind::Waterfall;
    wf.series = vec![Series { values: "Data!$B$2:$B$4".into(), ..Series::default() }];
    let mut names = Vec::new();
    let wf_xml = crate::chartex::write_chartex(&wb, 0, &wf, &mut names);
    assert!(wf_xml.contains("<cx:valScaling/>") && !wf_xml.contains("<cx:numFmt"), "{wf_xml}");

    // O6: Coloured default Scatter (no lines) preserves <c:symbol val="circle"/><c:size val="5"/>.
    let mut col_sc = dual_sc;
    col_sc.series = vec![Series {
        categories: Some("Data!$A$2:$A$4".into()),
        values: "Data!$B$2:$B$4".into(),
        color: Some(Color::Rgb(0x336699)),
        ..Series::default()
    }];
    let col_xml = write_chart(&wb, 0, &col_sc, "Book1");
    assert!(col_xml.contains(r#"<c:marker><c:symbol val="circle"/><c:size val="5"/><c:spPr><a:solidFill>"#), "{col_xml}");
}

#[test]
fn followup_review_xlsx_date_time_units_x2_visibility_axpos_order_and_picture_warning() {
    use gridcraft_model::TimeUnit;
    let wb = Workbook::default();

    // N2 + AX-5: dateAx round-trips baseTimeUnit / majorTimeUnit / minorTimeUnit in XSD order.
    let date_units_xml = format!(
        r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:lineChart><c:grouping val="standard"/>
  <c:ser><c:idx val="0"/><c:order val="0"/><c:cat><c:numRef><c:f>Data!$A$2:$A$4</c:f></c:numRef></c:cat><c:val><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:val></c:ser>
  <c:axId val="1"/><c:axId val="2"/>
</c:lineChart>
<c:dateAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/><c:max val="45658"/><c:min val="45292"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:numFmt formatCode="yyyy-mm" sourceLinked="0"/><c:crossAx val="2"/><c:baseTimeUnit val="days"/><c:majorUnit val="1"/><c:majorTimeUnit val="months"/><c:minorUnit val="1"/><c:minorTimeUnit val="days"/></c:dateAx>
<c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let dc = read_chart(&parse(date_units_xml.as_bytes()).unwrap()).unwrap().0;
    assert!(dc.x_axis.date_axis);
    assert_eq!(dc.x_axis.base_time_unit, Some(TimeUnit::Days));
    assert_eq!(dc.x_axis.major_time_unit, Some(TimeUnit::Months));
    assert_eq!(dc.x_axis.minor_time_unit, Some(TimeUnit::Days));
    let dc_out = write_chart(&wb, 0, &dc, "Book1");
    assert!(
        dc_out.contains(r#"<c:baseTimeUnit val="days"/><c:majorUnit val="1"/><c:majorTimeUnit val="months"/><c:minorUnit val="1"/><c:minorTimeUnit val="days"/></c:dateAx>"#),
        "{dc_out}"
    );
    let dc_back = read_chart(&parse(dc_out.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(dc_back.x_axis, dc.x_axis);

    // N3: Category chart with date_axis == false never emits bogus <c:dateAx> even if min/max present.
    let mut non_date = dc.clone();
    non_date.x_axis.date_axis = false;
    let non_date_out = write_chart(&wb, 0, &non_date, "Book1");
    assert!(non_date_out.contains("<c:catAx>") && !non_date_out.contains("<c:dateAx>"), "{non_date_out}");

    // AX-1 + N4b: Visible automatic X2 (`delete="0"`, default scaling) sets show_x2_axis=true and
    // round-trips visible; hidden X2 (`delete="1"`, even with scaling) stays hidden on save.
    let vis_auto_x2 = format!(
        r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:scatterChart><c:scatterStyle val="lineMarker"/>
  <c:ser><c:idx val="0"/><c:order val="0"/><c:xVal><c:numRef><c:f>Data!$A$2:$A$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:yVal></c:ser>
  <c:axId val="1"/><c:axId val="2"/>
</c:scatterChart>
<c:scatterChart><c:scatterStyle val="lineMarker"/>
  <c:ser><c:idx val="1"/><c:order val="1"/><c:xVal><c:numRef><c:f>Data!$C$2:$C$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>Data!$D$2:$D$4</c:f></c:numRef></c:yVal></c:ser>
  <c:axId val="3"/><c:axId val="4"/>
</c:scatterChart>
<c:valAx><c:axId val="1"/><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:valAx>
<c:valAx><c:axId val="2"/><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>
<c:valAx><c:axId val="3"/><c:delete val="0"/><c:axPos val="t"/><c:crossAx val="4"/></c:valAx>
<c:valAx><c:axId val="4"/><c:delete val="0"/><c:axPos val="r"/><c:crossAx val="3"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let vx = read_chart(&parse(vis_auto_x2.as_bytes()).unwrap()).unwrap().0;
    assert!(vx.show_x2_axis && vx.x2_axis.is_default());
    let vx_out = write_chart(&wb, 0, &vx, "Book1");
    assert!(
        vx_out.contains(r#"<c:axId val="3"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="t"/>"#),
        "{vx_out}"
    );

    let hidden_x2 = format!(
        r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:scatterChart><c:scatterStyle val="lineMarker"/>
  <c:ser><c:idx val="0"/><c:order val="0"/><c:xVal><c:numRef><c:f>Data!$A$2:$A$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:yVal></c:ser>
  <c:axId val="1"/><c:axId val="2"/>
</c:scatterChart>
<c:scatterChart><c:scatterStyle val="lineMarker"/>
  <c:ser><c:idx val="1"/><c:order val="1"/><c:xVal><c:numRef><c:f>Data!$C$2:$C$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>Data!$D$2:$D$4</c:f></c:numRef></c:yVal></c:ser>
  <c:axId val="3"/><c:axId val="4"/>
</c:scatterChart>
<c:valAx><c:axId val="1"/><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:valAx>
<c:valAx><c:axId val="2"/><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>
<c:valAx><c:axId val="3"/><c:scaling><c:orientation val="minMax"/><c:max val="200"/><c:min val="100"/></c:scaling><c:delete val="1"/><c:axPos val="t"/><c:crossAx val="4"/></c:valAx>
<c:valAx><c:axId val="4"/><c:delete val="0"/><c:axPos val="r"/><c:crossAx val="3"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let hx = read_chart(&parse(hidden_x2.as_bytes()).unwrap()).unwrap().0;
    assert!(!hx.show_x2_axis && hx.x2_axis.is_default());
    let hx_out = write_chart(&wb, 0, &hx, "Book1");
    assert!(hx_out.contains(r#"<c:axId val="3"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="1"/>"#), "{hx_out}");

    // AX-4: Identical axPos="b" with axis 10 hidden and axis 20 shown preserves group [10, 20] order
    // for both axis scaling and titles.
    let same_b = format!(
        r#"<c:chartSpace {NS}><c:chart><c:plotArea>
<c:scatterChart><c:scatterStyle val="lineMarker"/>
  <c:ser><c:idx val="0"/><c:order val="0"/><c:xVal><c:numRef><c:f>Data!$A$2:$A$4</c:f></c:numRef></c:xVal><c:yVal><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:yVal></c:ser>
  <c:axId val="10"/><c:axId val="20"/>
</c:scatterChart>
<c:valAx><c:axId val="10"/><c:scaling><c:orientation val="minMax"/><c:max val="760"/><c:min val="590"/></c:scaling><c:delete val="1"/><c:axPos val="b"/><c:title><c:tx><c:rich><a:p><a:r><a:t>XTitle</a:t></a:r></a:p></c:rich></c:tx></c:title><c:crossAx val="20"/></c:valAx>
<c:valAx><c:axId val="20"/><c:scaling><c:orientation val="minMax"/><c:max val="0.6"/><c:min val="0.25"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:title><c:tx><c:rich><a:p><a:r><a:t>YTitle</a:t></a:r></a:p></c:rich></c:tx></c:title><c:crossAx val="10"/></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let sb = read_chart(&parse(same_b.as_bytes()).unwrap()).unwrap().0;
    assert_eq!((sb.x_axis.min, sb.x_axis.max), (Some(590.0), Some(760.0)));
    assert_eq!((sb.y_axis.min, sb.y_axis.max), (Some(0.25), Some(0.6)));
    assert_eq!((sb.x_title.as_deref(), sb.y_title.as_deref()), (Some("XTitle"), Some("YTitle")));

    // AX-9: Importing a workbook with <c:symbol val="picture"/> surfaces a warning in ReadReport.
    let mut wb_pic = Workbook::default();
    let mut sh = Sheet::new("Data");
    for (r, (x, y)) in [(1.0, 2.0), (2.0, 4.0)].iter().enumerate() {
        sh.set_value(CellRef::new((r + 1) as u32, 0), Value::Number(*x));
        sh.set_value(CellRef::new((r + 1) as u32, 1), Value::Number(*y));
    }
    sh.charts.push(Chart {
        id: 1,
        kind: ChartKind::Scatter,
        anchor: Anchor { cell: CellRef::new(0, 3), width: 400.0, height: 260.0, ..Anchor::default() },
        title: None,
        series: vec![Series {
            categories: Some("Data!$A$2:$A$3".into()),
            values: "Data!$B$2:$B$3".into(),
            marker: Marker { symbol: Some(MarkerSymbol::Diamond), size: Some(8) },
            ..Series::default()
        }],
        legend: LegendPos::None,
        data_labels: false,
        data_table: None,
        gridlines: true,
        style: 2,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: None,
        y_title: None,
        x_axis: ChartAxis::default(),
        x2_axis: ChartAxis::default(),
        show_x2_axis: false,
        y_axis: ChartAxis::default(),
        y2_axis: ChartAxis::default(),
        source: None,
        by_rows: false,
        pivot: None,
    });
    wb_pic.sheets = vec![Arc::new(sh)];
    let base_bytes = crate::write_xlsx(&wb_pic).unwrap();
    let mut z_in = zip::ZipArchive::new(std::io::Cursor::new(&base_bytes)).unwrap();
    let mut out_buf = std::io::Cursor::new(Vec::new());
    {
        let mut z_out = zip::ZipWriter::new(&mut out_buf);
        let opts = zip::write::SimpleFileOptions::default();
        for idx in 0..z_in.len() {
            let mut f = z_in.by_index(idx).unwrap();
            let name = f.name().unwrap().into_owned();
            let mut data = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut data).unwrap();
            if name == "xl/charts/chart1.xml" {
                let xml = String::from_utf8(data).unwrap().replace(r#"val="diamond""#, r#"val="picture""#);
                data = xml.into_bytes();
            }
            z_out.start_file(&name, opts).unwrap();
            std::io::Write::write_all(&mut z_out, &data).unwrap();
        }
        z_out.finish().unwrap();
    }
    let (reopened, report) = crate::read_xlsx(&out_buf.into_inner()).unwrap();
    assert_eq!(reopened.sheets[0].charts[0].series[0].marker.symbol, None);
    assert!(report.warnings.iter().any(|w| w.contains("picture chart markers")), "expected picture marker warning in report: {:?}", report.warnings);

    // CodeRabbit Item 2: Promoted secondary-only scatter with show_x2_axis=true and automatic
    // (default) x2_axis exports x2_axis (auto scaling) on axId=1 rather than stale primary x_axis.
    let mut prom_x2 = reopened.sheets[0].charts[0].clone();
    prom_x2.series =
        vec![Series { categories: Some("Data!$A$2:$A$3".into()), values: "Data!$B$2:$B$3".into(), secondary: true, ..Series::default() }];
    prom_x2.x_axis = ChartAxis { min: Some(0.0), max: Some(10.0), ..ChartAxis::default() };
    prom_x2.x2_axis = ChartAxis::default();
    prom_x2.show_x2_axis = true;
    let prom_x2_xml = write_chart(&wb, 0, &prom_x2, "Book1");
    let prom_x2_back = read_chart(&parse(prom_x2_xml.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(prom_x2_back.x_axis, ChartAxis::default(), "promoted visible auto x2_axis should not inherit stale x_axis: {prom_x2_xml}");

    // CodeRabbit Item 6: Significant trailing whitespace in formatCode (e.g. "0\\ " or "0_ ")
    // round-trips verbatim through both DrawingML and ChartEx (BoxWhisker).
    let mut ws_dml = prom_x2.clone();
    ws_dml.series[0].secondary = false;
    ws_dml.show_x2_axis = false;
    ws_dml.x_axis = ChartAxis { num_fmt: Some(r"0\ ".into()), ..ChartAxis::default() };
    ws_dml.y_axis = ChartAxis { num_fmt: Some("0_ ".into()), ..ChartAxis::default() };
    let ws_dml_xml = write_chart(&wb, 0, &ws_dml, "Book1");
    assert!(ws_dml_xml.contains(r#"formatCode="0\ ""#), "{ws_dml_xml}");
    assert!(ws_dml_xml.contains(r#"formatCode="0_ ""#), "{ws_dml_xml}");
    let ws_dml_back = read_chart(&parse(ws_dml_xml.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(ws_dml_back.x_axis.num_fmt.as_deref(), Some(r"0\ "));
    assert_eq!(ws_dml_back.y_axis.num_fmt.as_deref(), Some("0_ "));

    let mut wb_cx = Workbook::default();
    let mut sh_cx = Sheet::new("Data");
    for (r, v) in [10.0, 20.0, 30.0, 40.0].iter().enumerate() {
        sh_cx.set_value(CellRef::new((r + 1) as u32, 0), Value::Number(*v));
    }
    let mut bw = ws_dml;
    bw.kind = ChartKind::BoxWhisker;
    bw.series = vec![Series { values: "Data!$A$2:$A$5".into(), ..Series::default() }];
    bw.x_axis = ChartAxis::default();
    bw.y_axis = ChartAxis { num_fmt: Some(r"0\ ".into()), ..ChartAxis::default() };
    sh_cx.charts.push(bw);
    wb_cx.sheets = vec![Arc::new(sh_cx)];
    let cx_bytes = crate::write_xlsx(&wb_cx).unwrap();
    let (cx_back, _) = crate::read_xlsx(&cx_bytes).unwrap();
    assert_eq!(cx_back.sheets[0].charts[0].y_axis.num_fmt.as_deref(), Some(r"0\ "));
}
