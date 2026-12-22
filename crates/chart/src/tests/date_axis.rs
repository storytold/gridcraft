//! A date axis (`c:dateAx`, ECMA-376 Part 1 §21.2.2.39): the points stand at their dates.

use std::cell::Cell;

use super::*;
use gridcraft_core::DateSystem;
use gridcraft_core::date::serial_from_ymd;
use gridcraft_model::{ChartDataTable, DateAxis, NumFmt, TimeUnit};

const W: f32 = 600.0;
const H: f32 = 300.0;

fn day(year: i64, month: i64, day: i64) -> Value {
    Value::Number(serial_from_ymd(DateSystem::D1900, year, month, day).unwrap())
}

/// `rows` of a date and a value in columns A and B.
fn book(rows: &[(Value, f64)]) -> Workbook {
    let mut wb = Workbook::new();
    let date = wb.styles.intern(Style { num_fmt: NumFmt::new("d-mmm-yyyy"), ..Style::default() });
    let s = wb.sheet_mut(0).unwrap();
    for (r, (category, value)) in (0..).zip(rows) {
        s.set_value(CellRef::new(r, 0), category.clone());
        s.set_style(CellRef::new(r, 0), date);
        s.set_value(CellRef::new(r, 1), Value::Number(*value));
    }
    wb
}

/// A chart over the first `rows` rows of a [`book`], with nothing around the plot but the axes.
fn plain(kind: ChartKind, rows: usize, date_axis: Option<DateAxis>) -> Chart {
    let series = Series { categories: Some(format!("$A$1:$A${rows}")), values: format!("$B$1:$B${rows}"), ..Series::default() };
    Chart {
        title: Some(String::new()),
        x_title: None,
        y_title: None,
        legend: LegendPos::None,
        data_labels: false,
        series: vec![series],
        date_axis,
        ..chart(kind)
    }
}

const DAYS: Option<DateAxis> = Some(DateAxis { base: Some(TimeUnit::Days), major: None, major_unit: None });

fn draw(wb: &Workbook, c: &Chart) -> Vec<Prim> {
    let p = render(c, &resolve(wb, 0, c), W, H, &ApproxMeasure);
    assert_sane(&p, W, H);
    p
}

/// The centres of the markers, in drawing order.
fn markers(prims: &[Prim]) -> Vec<[f32; 2]> {
    prims.iter().filter_map(|p| if let Prim::Circle { cx, cy, .. } = p { Some([*cx, *cy]) } else { None }).collect()
}

/// The date labels with their centres.
fn dates(prims: &[Prim]) -> Vec<(&str, f32)> {
    prims.iter().filter_map(|p| if let Prim::Text { text, x, .. } = p { text.contains('-').then_some((text.as_str(), *x)) } else { None }).collect()
}

/// The 1st, the 2nd twice (at midnight and at noon) and the 10th.
fn january() -> [(Value, f64); 4] {
    let noon = Value::Number(day(2026, 1, 2).to_number().unwrap() + 0.5);
    [(day(2026, 1, 1), 2.0), (day(2026, 1, 2), 4.0), (noon, 1.0), (day(2026, 1, 10), 3.0)]
}

#[test]
fn the_distance_between_points_follows_the_days() {
    for kind in [ChartKind::LineMarkers, ChartKind::Stock] {
        let x = markers(&draw(&book(&january()), &plain(kind, 4, DAYS)));
        let (one, none, eight) = (x[1][0] - x[0][0], x[2][0] - x[1][0], x[3][0] - x[2][0]);
        assert!(one > 10.0 && none == 0.0 && (eight - 8.0 * one).abs() < 0.1, "{kind:?}: {x:?}");
    }
}

#[test]
fn a_month_or_a_year_is_one_place() {
    // One day from the first date to the second, but the next month and year; then two of them on.
    let months = [(day(2026, 1, 31), 1.0), (day(2026, 2, 1), 2.0), (day(2026, 4, 30), 3.0)];
    let years = [(day(2024, 12, 31), 1.0), (day(2025, 1, 1), 2.0), (day(2027, 6, 30), 3.0)];
    for (base, rows) in [(TimeUnit::Months, months), (TimeUnit::Years, years)] {
        let axis = DateAxis { base: Some(base), ..DateAxis::default() };
        let x = markers(&draw(&book(&rows), &plain(ChartKind::LineMarkers, 3, Some(axis))));
        let (one, two) = (x[1][0] - x[0][0], x[2][0] - x[1][0]);
        assert!(one > 10.0 && (two - 2.0 * one).abs() < 0.1, "{base:?}: {x:?}");
    }
}

#[test]
fn the_order_of_the_rows_does_not_matter() {
    let mut newest_first = january();
    newest_first.reverse();
    for kind in [ChartKind::LineMarkers, ChartKind::Area, ChartKind::ColumnClustered, ChartKind::BarClustered, ChartKind::Stock] {
        let c = plain(kind, 4, DAYS);
        assert_eq!(draw(&book(&newest_first), &c), draw(&book(&january()), &c), "{kind:?}");
    }
}

#[test]
fn a_row_without_a_date_keeps_the_text_axis() {
    for category in [Value::text("later"), Value::Number(-1.0), Value::Number(1e9), Value::Empty] {
        let mut rows = january();
        rows[1].0 = category.clone();
        let wb = book(&rows);
        assert_eq!(draw(&wb, &plain(ChartKind::LineMarkers, 4, DAYS)), draw(&wb, &plain(ChartKind::LineMarkers, 4, None)), "{category:?}");
    }
}

#[test]
fn blank_rows_in_the_range_take_no_place() {
    let wb = book(&january());
    assert_eq!(draw(&wb, &plain(ChartKind::LineMarkers, 9, DAYS)), draw(&wb, &plain(ChartKind::LineMarkers, 4, DAYS)));
}

#[test]
fn a_chart_that_is_not_drawn_along_the_dates_is_unchanged() {
    let mut rows = january();
    rows.reverse();
    let wb = book(&rows);
    let table = Chart { data_table: Some(ChartDataTable::default()), ..plain(ChartKind::Line, 4, DAYS) };
    let mut levels = plain(ChartKind::Line, 4, DAYS);
    levels.series[0].categories = Some("$A$1:$B$4".into());
    for c in [plain(ChartKind::Pie, 4, DAYS), plain(ChartKind::Radar, 4, DAYS), table, levels] {
        assert_eq!(draw(&wb, &c), draw(&wb, &Chart { date_axis: None, ..c.clone() }), "{:?}", c.kind);
    }
}

#[test]
fn labels_stand_whole_steps_apart_and_do_not_overlap() {
    let steps = |major, unit| Some(DateAxis { base: Some(TimeUnit::Days), major: Some(major), major_unit: Some(unit) });
    // Six days; eight weeks, with a label under the last day; a year and a half; the whole calendar.
    for (first, last) in [((2026, 1), (2026, 1, 20)), ((2026, 1), (2026, 3, 12)), ((2026, 1), (2027, 6, 30)), ((1900, 1), (9999, 12, 31))] {
        let wb = book(&[(day(first.0, first.1, 15), 1.0), (day(last.0, last.1, last.2), 2.0)]);
        for (axis, whole) in [(DAYS, ""), (steps(1.0, TimeUnit::Months), "15-"), (steps(2.0, TimeUnit::Years), "15-Jan-")] {
            let p = draw(&wb, &plain(ChartKind::Line, 2, axis));
            let l = dates(&p);
            assert!(l[0].0.starts_with("15-Jan-") && l.iter().all(|(t, _)| t.starts_with(whole)), "{axis:?}: {l:?}");
            let half = |t: &str| ApproxMeasure.text_width(t, 9.0, false) / 2.0;
            let apart = |w: &[(&str, f32)]| w[1].1 - w[0].1 > half(w[0].0) + half(w[1].0);
            assert!(l.windows(2).all(apart) && (l.len() > 3 || !whole.is_empty()), "{axis:?}: {l:?}");
            assert!(l.iter().all(|(t, x)| x - half(t) >= 0.0 && x + half(t) <= W), "{axis:?}: {l:?}");
        }
    }
}

#[test]
fn a_span_of_thousands_of_years_takes_no_more_work_than_one_of_decades() {
    struct Counting(Cell<usize>);
    impl Measure for Counting {
        fn text_width(&self, text: &str, size: f32, bold: bool) -> f32 {
            self.0.set(self.0.get() + 1);
            ApproxMeasure.text_width(text, size, bold)
        }
    }
    for kind in [ChartKind::LineMarkers, ChartKind::ColumnClustered, ChartKind::Stock] {
        let work = |last: Value| {
            let (wb, c, m) = (book(&[(day(1900, 1, 1), 1.0), (last, 2.0)]), plain(kind, 2, DAYS), Counting(Cell::new(0)));
            render(&c, &resolve(&wb, 0, &c), W, H, &m).len() + m.0.get()
        };
        let (decades, millennia) = (work(day(1950, 1, 1)), work(day(9999, 12, 31)));
        assert!(millennia <= decades + 50, "{kind:?}: {millennia} steps, {decades} for the short span");
    }
}

#[test]
fn a_few_points_stay_visible_on_a_long_axis() {
    // Twelve dates in ten years of days: each day is far narrower than a pixel.
    let rows: Vec<(Value, f64)> = (0..12).map(|k| (day(2016, 1 + 10 * k, 1), 5.0 + k as f64)).collect();
    let wb = book(&rows);
    assert_eq!(markers(&draw(&wb, &plain(ChartKind::LineMarkers, 12, DAYS))).len(), 12);
    let columns: Vec<f32> = draw(&wb, &plain(ChartKind::ColumnClustered, 12, DAYS))
        .iter()
        .filter_map(|p| if let Prim::Rect { w, stroke: None, .. } = p { Some(*w) } else { None })
        .collect();
    assert!(columns.len() == 12 && columns.iter().all(|w| *w > 0.9), "{columns:?}");
}

#[test]
fn a_trendline_is_straight_along_the_dates() {
    // A millimetre a day, read on uneven dates: a line through every point.
    let rows = [(day(2026, 1, 1), 1.0), (day(2026, 1, 2), 2.0), (day(2026, 1, 10), 10.0)];
    let mut c = plain(ChartKind::LineMarkers, 3, DAYS);
    c.series[0].trendlines = vec![Trendline { color: Some(Color::rgb(1, 2, 3)), ..Trendline::default() }];
    let p = draw(&book(&rows), &c);
    let line = lines_of(&p, [1, 2, 3, 255])[0];
    let ([x0, y0], [x1, y1]) = (line[0], line[line.len() - 1]);
    for [x, y] in markers(&p) {
        assert!((y0 + (x - x0) / (x1 - x0) * (y1 - y0) - y).abs() < 0.5, "{x}, {y} is off {line:?}");
    }
}

#[test]
fn the_1904_date_system_places_and_labels_the_same_days() {
    let mut wb = book(&january().map(|(d, v)| (Value::Number(d.to_number().unwrap() - 1462.0), v)));
    wb.date_system = DateSystem::D1904;
    let c = plain(ChartKind::LineMarkers, 4, DAYS);
    assert_eq!(draw(&wb, &c), draw(&book(&january()), &c));
}
