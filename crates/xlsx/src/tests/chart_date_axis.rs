//! A date axis (`c:dateAx`, ECMA-376 Part 1 §21.2.2.39) and its time units are read, and written
//! again for a chart that was edited.

use gridcraft_core::{CellRef, DateSystem, Value};
use gridcraft_model::{Chart, DateAxis, Series, TimeUnit, Workbook};

use crate::chart::{read_chart, write_chart};

fn read(xml: &str) -> Chart {
    read_chart(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap().0
}

/// A line chart over A1:B3 of the first sheet, with `axis` under it.
fn line_chart(axis: &str) -> Chart {
    read(&format!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:plotArea>
        <c:lineChart><c:grouping val="standard"/><c:ser><c:idx val="0"/><c:order val="0"/>
        <c:cat><c:numRef><c:f>Sheet1!$A$1:$A$3</c:f></c:numRef></c:cat><c:val><c:numRef><c:f>Sheet1!$B$1:$B$3</c:f></c:numRef></c:val>
        </c:ser><c:axId val="1"/><c:axId val="2"/></c:lineChart>{axis}<c:valAx><c:axId val="2"/><c:axPos val="l"/></c:valAx>
        </c:plotArea></c:chart></c:chartSpace>"#
    ))
}

fn date_axis(units: &str) -> String {
    format!(r#"<c:dateAx><c:axId val="1"/><c:axPos val="b"/>{units}</c:dateAx>"#)
}

/// A workbook with `categories` in A1:A3.
fn book(categories: [Value; 3]) -> Workbook {
    let mut wb = Workbook::new();
    let sheet = wb.sheet_mut(0).unwrap();
    for (row, category) in (0..).zip(categories) {
        sheet.set_value(CellRef::new(row, 0), category);
        sheet.set_value(CellRef::new(row, 1), Value::Number(1.0));
    }
    wb
}

fn days() -> [Value; 3] {
    [46023.0, 46024.0, 46032.0].map(Value::Number)
}

#[test]
fn a_date_axis_and_its_units_survive_an_edit() {
    let given = DateAxis { base: Some(TimeUnit::Months), major: Some(3.0), major_unit: Some(TimeUnit::Years) };
    let units = r#"<c:baseTimeUnit val="months"/><c:majorUnit val="3"/><c:majorTimeUnit val="years"/>"#;
    for (units, axis) in [(units, given), ("", DateAxis::default())] {
        let mut c = line_chart(&date_axis(units));
        assert_eq!(c.date_axis, Some(axis));
        c.title = Some("Edited".into());
        let xml = write_chart(&book(days()), 0, &c, "");
        // In the order of the schema (CT_DateAx).
        assert!(xml.contains(&format!(r#"<c:auto val="0"/><c:lblOffset val="100"/>{units}</c:dateAx>"#)), "{xml}");
        assert_eq!(read(&xml).date_axis, c.date_axis);
    }
}

#[test]
fn a_category_axis_that_picks_its_kind_from_the_data_is_read_as_a_text_axis() {
    let c = line_chart(r#"<c:catAx><c:axId val="1"/><c:axPos val="b"/><c:auto val="1"/></c:catAx>"#);
    assert_eq!(c.date_axis, None);
}

#[test]
fn both_category_axes_of_a_chart_are_date_axes() {
    let mut c = line_chart(&date_axis(""));
    c.series.push(Series { secondary: true, ..c.series[0].clone() });
    let xml = write_chart(&book(days()), 0, &c, "");
    assert_eq!((xml.matches("<c:dateAx>").count(), xml.matches("<c:catAx>").count()), (2, 0), "{xml}");
}

#[test]
fn dates_are_written_as_numbers_of_the_workbooks_date_system() {
    let c = line_chart(&date_axis(""));
    let mut wb = book(days());
    let xml = write_chart(&wb, 0, &c, "");
    assert!(xml.contains("<c:cat><c:numRef>") && xml.contains(r#"<c:pt idx="2"><c:v>46032</c:v></c:pt>"#), "{xml}");
    assert!(!xml.contains("date1904"), "{xml}");
    wb.date_system = DateSystem::D1904;
    let xml = write_chart(&wb, 0, &c, "");
    assert!(xml.contains(r#"<c:date1904 val="1"/><c:roundedCorners"#), "{xml}");
    // Text among the dates stays readable for a program that shows the saved labels.
    let [first, _, last] = days();
    let xml = write_chart(&book([first, Value::text("later"), last]), 0, &c, "");
    assert!(xml.contains("<c:cat><c:strRef>") && xml.contains("<c:v>later</c:v>"), "{xml}");
}
