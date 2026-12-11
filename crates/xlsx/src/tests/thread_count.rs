//! The calculation-thread count a file gives (`calcPr`'s `concurrentManualCount`), for every
//! shape of the attribute: a count is digits after an optional `+`, with any number of leading
//! zeros, and anything else gives the automatic count with a warning naming the attribute.

use gridcraft_model::CalcSettings;

use crate::read_xlsx;

/// A one-sheet file whose `calcPr` carries `attrs`.
fn book_with(attrs: &str) -> Vec<u8> {
    let wbx = format!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets><calcPr {attrs}/></workbook>"#
    );
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
    let ws = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;
    super::make_zip(&[
        ("[Content_Types].xml", super::CT.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", wbx.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", ws.as_bytes()),
    ])
}

/// The thread count read from a file whose `concurrentManualCount` is `count`, and the warnings
/// about the count: those naming the attribute, and the one saying the count was changed.
fn read_count(count: &str) -> (u32, Vec<String>) {
    let (wb, report) = read_xlsx(&book_with(&format!(r#"concurrentManualCount="{count}""#))).unwrap();
    let named = report.warnings.into_iter().filter(|w| w.contains("concurrentManualCount") || w.contains("Calculation threads")).collect();
    (wb.calc.threads, named)
}

#[test]
fn a_thread_count_is_read_only_from_digits() {
    let max = CalcSettings::MAX_THREADS;
    let overlong = "98765432109876543210987654321";
    // The attribute, the count kept, and a part of the one warning about it (none for a count
    // within the limit).
    for (count, kept, warning) in [
        ("0", 1, Some("is 0; Excel reads that as one thread")),
        ("1", 1, None),
        ("1024", max, None),
        ("1025", max, Some("Calculation threads changed from 1025 to 1024 on import.")),
        ("+5", 5, None),
        ("007", 7, None),
        (overlong, max, Some("from 98765432109876543210987654321 to 1024")),
        (&format!("{overlong}x"), 0, Some("is not a count")),
        ("x42", 0, Some(r#""x42" is not a count"#)),
        ("", 0, Some(r#""" is not a count"#)),
        ("   ", 0, Some(r#""" is not a count"#)),
        ("-1", 0, Some(r#""-1" is not a count"#)),
        ("1e3", 0, Some(r#""1e3" is not a count"#)),
        ("2.5", 0, Some(r#""2.5" is not a count"#)),
    ] {
        let (threads, named) = read_count(count);
        assert_eq!(threads, kept, "{count:?}");
        match warning {
            Some(text) => assert!(named.len() == 1 && named[0].contains(text), "{count:?}: {named:?}"),
            None => assert!(named.is_empty(), "{count:?}: {named:?}"),
        }
    }
}

/// A value that is not a count is quoted whole up to 40 characters, and cut after the fortieth
/// past that; a count too long for any number is above the limit, shown without its sign and
/// leading zeros.
#[test]
fn a_thread_attribute_is_quoted_whole_up_to_forty_characters() {
    let forty: String = "9x.é-".chars().cycle().take(40).collect();
    let forty_one = format!("{forty}7");
    let (threads, named) = read_count(&forty);
    assert!(threads == 0 && named.len() == 1 && named[0].contains(&format!("{forty:?} is not a count")), "{named:?}");
    let (threads, named) = read_count(&forty_one);
    assert!(threads == 0 && named.len() == 1 && named[0].contains(&format!("{:?} is not a count", format!("{forty}…"))), "{named:?}");
    let overflowing = format!("+00{}", "31415926535897932384626".repeat(2));
    let (threads, named) = read_count(&overflowing);
    let shown = format!("{}…", &overflowing[3..43]);
    assert!(threads == CalcSettings::MAX_THREADS && named.len() == 1 && named[0].contains(&format!("from {shown} to 1024")), "{named:?}");
}

/// A long thread attribute gives a short warning: the value is shown cut, whatever its length,
/// and a cut never splits a character.
#[test]
fn a_long_thread_attribute_gives_a_short_warning() {
    let long = 200_000;
    let digits: String = "73019".chars().cycle().take(long).collect();
    let junk: String = "ab9é".chars().cycle().take(long).collect();
    for (attrs, kept_threads) in [
        (format!(r#"concurrentManualCount="{digits}""#), CalcSettings::MAX_THREADS),
        (format!(r#"concurrentManualCount="{junk}""#), 0),
        (format!(r#"concurrentManualCount="{digits}7.5""#), 0),
        (format!(r#"concurrentCalc="{junk}""#), 0),
    ] {
        let label: String = attrs.chars().take(40).collect();
        let (wb, report) = read_xlsx(&book_with(&attrs)).unwrap();
        assert_eq!(wb.calc.threads, kept_threads, "{label}");
        let named: Vec<&String> = report.warnings.iter().filter(|w| w.contains("calcPr: concurrent") || w.contains("Calculation threads")).collect();
        assert_eq!(named.len(), 1, "{label}: {named:?}");
        assert!(named[0].len() < 200 && named[0].contains('…'), "{label}: {}", named[0]);
    }
}
