//! Series ownership: which series the renderer says it drew each primitive with.
//!
//! The UI selects a series by ownership rather than by colour, so these tests pin what the renderer
//! records: a series' own bars, markers, lines and picture tiles belong to it, and the chart's
//! furniture belongs to no series at all.

use gridcraft_model::ChartSeriesFormat;

use super::*;

const SAME: Rgba = [12, 120, 200, 255];

/// A 1×1 opaque-red PNG, for a series' picture fill.
const RED_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP4z8DwHwAFAAH/VscvDQAAAABJRU5ErkJggg==";

/// A bare column chart with two series drawn in exactly the same colour.
fn twin_chart() -> (Chart, ChartData) {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.x_title = None;
    c.y_title = None;
    let data = ChartData {
        categories: ["A", "B"].map(String::from).to_vec(),
        series: vec![series("First", &[4.0, 1.0], SAME, c.kind), series("Second", &[2.0, 3.0], SAME, c.kind)],
        ..Default::default()
    };
    (c, data)
}

fn red_picture() -> gridcraft_model::ChartPictureFill {
    gridcraft_model::ChartPictureFill {
        data: std::sync::Arc::new(gridcraft_model::b64::decode(RED_PNG_B64).unwrap_or_default()),
        mime: "image/png".into(),
        tile: None,
        ..Default::default()
    }
}

/// The left-to-right x of the bars `want` owns.
fn owned_bars(drawing: &Drawing, want: usize) -> Vec<f32> {
    let mut xs: Vec<f32> = drawing
        .prims
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match p {
            Prim::Rect { x, fill: Some(c), .. } if drawing.owner(i) == Some(want) && *c == SAME => Some(*x),
            _ => None,
        })
        .collect();
    xs.sort_by(f32::total_cmp);
    xs
}

/// The owners of every image primitive, in paint order.
fn image_owners(drawing: &Drawing) -> Vec<Option<usize>> {
    drawing.prims.iter().enumerate().filter(|(_, p)| matches!(**p, Prim::Image { .. })).map(|(i, _)| drawing.owner(i)).collect()
}

#[test]
fn two_series_in_one_colour_each_own_their_own_bars() {
    let (c, data) = twin_chart();
    let drawing = render_drawing(&c, &data, 480.0, 320.0, &ApproxMeasure);
    assert_eq!(drawing.owners.len(), drawing.prims.len(), "one owner per primitive");
    let (first, second) = (owned_bars(&drawing, 0), owned_bars(&drawing, 1));
    assert_eq!(first.len(), 2, "series 0 owns its two bars: {first:?}");
    assert_eq!(second.len(), 2, "series 1 owns its two bars: {second:?}");
    // Clustered columns put the first series left of the second: colour cannot tell them apart.
    assert!(first[0] < second[0] && first[1] < second[1], "series 0's bars are the left pair: {first:?} vs {second:?}");
    assert!(owned_bars(&drawing, 2).is_empty(), "a series that does not exist owns nothing");
}

#[test]
fn chart_furniture_belongs_to_no_series() {
    let (c, data) = twin_chart();
    let drawing = render_drawing(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let gridlines = drawing
        .prims
        .iter()
        .enumerate()
        .filter(|(i, _)| drawing.owner(*i).is_none())
        .filter(|(_, p)| matches!(**p, Prim::Line { color, .. } if color == [0xD9, 0xD9, 0xD9, 0xFF]))
        .count();
    assert!(gridlines > 0, "the gridlines are painted with no owner");
}

#[test]
fn a_picture_filled_bar_is_its_series_geometry() {
    let (mut c, data) = twin_chart();
    c.format.series.insert(1, ChartSeriesFormat { picture: Some(red_picture()), ..Default::default() });
    let drawing = render_drawing(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let owners = image_owners(&drawing);
    assert!(!owners.is_empty(), "the picture bar paints image primitives");
    assert!(owners.iter().all(|o| *o == Some(1)), "every tile of series 1's bar belongs to series 1: {owners:?}");
}

#[test]
fn a_chart_area_picture_has_no_series_owner() {
    let (mut c, data) = twin_chart();
    c.format.chart_area.picture = Some(red_picture());
    let drawing = render_drawing(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let owners = image_owners(&drawing);
    assert!(!owners.is_empty(), "the chart area paints its picture");
    assert!(owners.iter().all(Option::is_none), "a background picture is the chart area's, not a series': {owners:?}");
}

#[test]
fn stock_primitives_belong_to_the_series_that_drew_them() {
    let mut c = chart(ChartKind::Stock);
    c.title = None;
    c.legend = LegendPos::None;
    let data = ChartData {
        categories: ["A", "B", "C"].map(String::from).to_vec(),
        series: vec![
            series("High", &[10.0, 12.0, 11.0], [10, 20, 30, 255], c.kind),
            series("Low", &[5.0, 6.0, 7.0], [40, 50, 60, 255], c.kind),
            series("Close", &[7.0, 8.0, 9.0], [70, 80, 90, 255], c.kind),
        ],
        ..Default::default()
    };
    let drawing = render_drawing(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let stock = [0x40, 0x40, 0x40, 255];
    let mut owners = std::collections::BTreeSet::new();
    let mut stems = std::collections::BTreeSet::new();
    let mut ticks = std::collections::BTreeSet::new();
    for (i, p) in drawing.prims.iter().enumerate() {
        let stock_prim = match p {
            Prim::Line { color, .. } => *color == stock,
            Prim::Rect { fill: Some(f), stroke: Some((s, _)), .. } => *f == stock || *s == stock,
            Prim::Circle { fill: Some(f), .. } => *f == stock,
            _ => false,
        };
        if !stock_prim {
            continue;
        }
        let owner = drawing.owner(i);
        owners.insert(owner);
        if let Prim::Line { pts, .. } = p
            && pts.len() >= 2
        {
            if (pts[0][0] - pts[1][0]).abs() < 0.5 {
                stems.insert(owner);
            }
            if (pts[0][1] - pts[1][1]).abs() < 0.5 {
                ticks.insert(owner);
            }
        }
    }
    assert_eq!(stems, std::collections::BTreeSet::from([Some(0)]), "vertical high-low stems belong to High");
    assert_eq!(ticks, std::collections::BTreeSet::from([Some(2)]), "horizontal close ticks belong to Close");
    assert!(!owners.contains(&None), "every stock primitive has an owner: {owners:?}");
}
