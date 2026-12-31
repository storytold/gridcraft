//! A chart title that a file keeps without text is automatic: the chart shows the name of its only
//! series there, and no save writes that name into the title.

use gridcraft_chart::{ApproxMeasure, HAlign, Prim, render, resolve};
use gridcraft_engine::{Session, io};
use serde_json::json;

use crate::chart_workbook_names::{chart_xml, edit_chart};

/// Parcels per depot with a column chart whose title element has no text.
fn depots() -> Vec<u8> {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Depot", "Parcels"], ["North", 40], ["South", 25], ["West", 60]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:B4", "type": "column", "title": ""})).unwrap();
    edit_chart(&save(&s), |xml| {
        xml.replace(r#"<c:autoTitleDeleted val="1"/>"#, r#"<c:title><c:overlay val="0"/></c:title><c:autoTitleDeleted val="0"/>"#)
    })
}

fn open(bytes: &[u8]) -> Session {
    let mut s = Session::new();
    s.execute("file.open", json!({"name": "depots.xlsx", "base64": io::base64_encode(bytes)})).unwrap();
    s
}

fn save(s: &Session) -> Vec<u8> {
    io::save_bytes(&s.doc().unwrap().wb, "depots.xlsx").unwrap()
}

/// The text centred along the top edge of the drawn chart.
fn shown_title(s: &Session) -> Option<String> {
    let wb = &s.doc().unwrap().wb;
    let chart = &wb.active().unwrap().charts[0];
    let (w, h) = (chart.anchor.width, chart.anchor.height);
    render(chart, &resolve(wb, wb.active_sheet(), chart), w, h, &ApproxMeasure).into_iter().find_map(|p| match p {
        Prim::Text { y, text, align: HAlign::Center, .. } if y < h / 10.0 => Some(text),
        _ => None,
    })
}

#[test]
fn an_automatic_title_shows_the_series_name_and_stays_out_of_the_file() {
    let file = depots();
    let mut s = open(&file);
    assert_eq!(shown_title(&s).as_deref(), Some("Parcels"));

    // The title follows the cell that names the series, and the file keeps its title element.
    s.execute("cell.set", json!({"cell": "B1", "input": "Crates"})).unwrap();
    assert_eq!(shown_title(&s).as_deref(), Some("Crates"));
    assert_eq!(chart_xml(&save(&s)), chart_xml(&file));

    // An edited chart is written anew: still no title text, and the title is automatic again.
    s.execute("chart.set", json!({"legend": "right"})).unwrap();
    let saved = save(&s);
    assert!(!chart_xml(&saved).contains("<a:t>"), "{}", chart_xml(&saved));
    assert_eq!(shown_title(&open(&saved)).as_deref(), Some("Crates"));
}
