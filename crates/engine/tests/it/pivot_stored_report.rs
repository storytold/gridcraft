//! GETPIVOTDATA on reports a German-language spreadsheet program stored: their fixed captions
//! ("Gesamtergebnis", "(Leer)") and header cells aren't the ones GridCraft writes, and one report's
//! source is in another workbook. The workbook is built here, in code, with invented data.

use std::io::{Read as _, Write as _};

use gridcraft_engine::Session;
use gridcraft_engine::core::{CellError, CellRef, Value};
use serde_json::json;

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";

fn rels(list: &[(&str, &str)]) -> String {
    let mut s = format!(r#"<Relationships xmlns="{PKG_REL}">"#);
    for (i, (kind, target)) in list.iter().enumerate() {
        s.push_str(&format!(r#"<Relationship Id="rId{}" Type="{REL}/{kind}" Target="{target}"/>"#, i + 1));
    }
    s + "</Relationships>"
}

/// A worksheet of `(cell, content)`: a number as it is, anything else as text.
fn sheet(rows: &[(u32, &[(&str, &str)])]) -> String {
    let mut s = format!(r#"<worksheet xmlns="{MAIN}"><sheetData>"#);
    for (r, cells) in rows {
        s.push_str(&format!(r#"<row r="{r}">"#));
        for (at, v) in *cells {
            s.push_str(&match v.parse::<f64>() {
                Ok(_) => format!(r#"<c r="{at}"><v>{v}</v></c>"#),
                Err(_) => format!(r#"<c r="{at}" t="inlineStr"><is><t>{v}</t></is></c>"#),
            });
        }
        s.push_str("</row>");
    }
    s + "</sheetData></worksheet>"
}

/// "Daten" is the source of the PivotTable at Bericht!A3:E6 (years and months in columns, the one
/// value field named in the row area); the one at Bericht!H3:I7 has its source in another workbook.
/// `link` is the relationship type of its cache's link to that workbook, and `target` the workbook.
fn workbook(link: &str, target: &str) -> Vec<u8> {
    let workbook = format!(
        r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Daten" sheetId="1" r:id="rId1"/><sheet name="Bericht" sheetId="2" r:id="rId2"/></sheets><pivotCaches><pivotCache cacheId="1" r:id="rId3"/><pivotCache cacheId="2" r:id="rId4"/></pivotCaches></workbook>"#
    );
    let data = sheet(&[
        (1, &[("A1", "Jahr"), ("B1", "Monat"), ("C1", "Menge")]),
        (2, &[("A2", "2025"), ("B2", "2"), ("C2", "20")]),
        (3, &[("A3", "2025"), ("B3", "1"), ("C3", "10")]),
        (4, &[("A4", "2026"), ("B4", "1"), ("C4", "30")]),
    ]);
    let report = sheet(&[
        (3, &[("B3", "Jahr"), ("C3", "Monat"), ("H3", "Zeilenbeschriftungen"), ("I3", "Summe von Wert")]),
        (4, &[("B4", "2025"), ("D4", "2026"), ("E4", "Gesamtergebnis"), ("H4", "DE"), ("I4", "5")]),
        (5, &[("B5", "1"), ("C5", "2"), ("D5", "1"), ("H5", "EU"), ("I5", "7")]),
        (6, &[("A6", "Summe von Menge"), ("B6", "10"), ("C6", "20"), ("D6", "30"), ("E6", "60"), ("H6", "(Leer)")]),
        (7, &[("H7", "Gesamtergebnis"), ("I7", "12")]),
    ]);
    let cache1 = format!(
        r#"<pivotCacheDefinition xmlns="{MAIN}" saveData="0"><cacheSource type="worksheet"><worksheetSource ref="A1:C4" sheet="Daten"/></cacheSource><cacheFields count="3"><cacheField name="Jahr" numFmtId="0"><sharedItems containsSemiMixedTypes="0" containsString="0" containsNumber="1" containsInteger="1" minValue="2025" maxValue="2026" count="2"><n v="2025"/><n v="2026"/></sharedItems></cacheField><cacheField name="Monat" numFmtId="0"><sharedItems containsSemiMixedTypes="0" containsString="0" containsNumber="1" containsInteger="1" minValue="1" maxValue="2" count="2"><n v="2"/><n v="1"/></sharedItems></cacheField><cacheField name="Menge" numFmtId="0"><sharedItems/></cacheField></cacheFields></pivotCacheDefinition>"#
    );
    let table1 = format!(
        r#"<pivotTableDefinition xmlns="{MAIN}" name="Mengen" cacheId="1" dataOnRows="1" dataCaption="Werte" compact="0" compactData="0"><location ref="A3:E6" firstHeaderRow="1" firstDataRow="3" firstDataCol="1"/><pivotFields count="3"><pivotField axis="axisCol" compact="0" outline="0" showAll="0" defaultSubtotal="0"><items count="2"><item x="0"/><item x="1"/></items></pivotField><pivotField axis="axisCol" compact="0" outline="0" showAll="0" defaultSubtotal="0"><items count="2"><item x="1"/><item x="0"/></items></pivotField><pivotField dataField="1" compact="0" outline="0" showAll="0"/></pivotFields><rowItems count="1"><i/></rowItems><colFields count="2"><field x="0"/><field x="1"/></colFields><colItems count="4"><i><x/><x/></i><i r="1"><x v="1"/></i><i><x v="1"/><x/></i><i t="grand"><x/></i></colItems><dataFields count="1"><dataField name="Summe von Menge" fld="2" baseField="0" baseItem="0"/></dataFields></pivotTableDefinition>"#
    );
    let cache2 = format!(
        r#"<pivotCacheDefinition xmlns="{MAIN}" xmlns:r="{REL}" saveData="0"><cacheSource type="worksheet"><worksheetSource name="Liste" r:id="rId1"/></cacheSource><cacheFields count="2"><cacheField name="Region" numFmtId="0"><sharedItems containsBlank="1" count="3"><s v="EU"/><s v="DE"/><m/></sharedItems></cacheField><cacheField name="Wert" numFmtId="0"><sharedItems/></cacheField></cacheFields></pivotCacheDefinition>"#
    );
    let table2 = format!(
        r#"<pivotTableDefinition xmlns="{MAIN}" name="Regionen" cacheId="2" dataCaption="Werte" outline="1" outlineData="1"><location ref="H3:I7" firstHeaderRow="1" firstDataRow="1" firstDataCol="1"/><pivotFields count="2"><pivotField axis="axisRow" showAll="0"><items count="4"><item x="1"/><item x="0"/><item x="2"/><item t="default"/></items></pivotField><pivotField dataField="1" showAll="0"/></pivotFields><rowFields count="1"><field x="0"/></rowFields><rowItems count="4"><i><x/></i><i><x v="1"/></i><i><x v="2"/></i><i t="grand"><x/></i></rowItems><colItems count="1"><i/></colItems><dataFields count="1"><dataField name="Summe von Wert" fld="1" baseField="0" baseItem="0"/></dataFields></pivotTableDefinition>"#
    );
    let types: String = [
        ("workbook", "sheet.main"),
        ("worksheets/sheet1", "worksheet"),
        ("worksheets/sheet2", "worksheet"),
        ("pivotTables/pivotTable1", "pivotTable"),
        ("pivotTables/pivotTable2", "pivotTable"),
        ("pivotCache/pivotCacheDefinition1", "pivotCacheDefinition"),
        ("pivotCache/pivotCacheDefinition2", "pivotCacheDefinition"),
    ]
    .iter()
    .map(|(part, ty)| format!(r#"<Override PartName="/xl/{part}.xml" ContentType="{CT}.{ty}+xml"/>"#))
    .collect();
    let parts = [
        (
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>{types}</Types>"#
            ),
        ),
        ("_rels/.rels", rels(&[("officeDocument", "xl/workbook.xml")])),
        ("xl/workbook.xml", workbook),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[
                ("worksheet", "worksheets/sheet1.xml"),
                ("worksheet", "worksheets/sheet2.xml"),
                ("pivotCacheDefinition", "pivotCache/pivotCacheDefinition1.xml"),
                ("pivotCacheDefinition", "pivotCache/pivotCacheDefinition2.xml"),
            ]),
        ),
        ("xl/worksheets/sheet1.xml", data),
        ("xl/worksheets/sheet2.xml", report),
        (
            "xl/worksheets/_rels/sheet2.xml.rels",
            rels(&[("pivotTable", "../pivotTables/pivotTable1.xml"), ("pivotTable", "../pivotTables/pivotTable2.xml")]),
        ),
        ("xl/pivotTables/pivotTable1.xml", table1),
        ("xl/pivotTables/_rels/pivotTable1.xml.rels", rels(&[("pivotCacheDefinition", "../pivotCache/pivotCacheDefinition1.xml")])),
        ("xl/pivotTables/pivotTable2.xml", table2),
        ("xl/pivotTables/_rels/pivotTable2.xml.rels", rels(&[("pivotCacheDefinition", "../pivotCache/pivotCacheDefinition2.xml")])),
        ("xl/pivotCache/pivotCacheDefinition1.xml", cache1),
        ("xl/pivotCache/pivotCacheDefinition2.xml", cache2),
        (
            "xl/pivotCache/_rels/pivotCacheDefinition2.xml.rels",
            format!(
                r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Type="{link}" Target="{target}" TargetMode="External"/></Relationships>"#
            ),
        ),
    ];
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, xml) in parts {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn open(bytes: &[u8]) -> Session {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bericht.xlsx");
    std::fs::write(&path, bytes).unwrap();
    let mut s = Session::new();
    s.execute("file.open", json!({"path": path})).unwrap();
    s
}

/// What `formula` gives when entered on the Daten sheet.
fn eval(s: &mut Session, formula: &str) -> Value {
    s.execute("cell.set", json!({"cell": "Daten!K1", "input": formula})).unwrap();
    let wb = &s.doc().unwrap().wb;
    wb.sheet(0).unwrap().value(CellRef::parse("K1").unwrap())
}

/// A link to a saved workbook, and to one that had no path yet.
const LINKS: [(&str, &str); 2] = [
    ("http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLinkPath", "file:///nowhere/liste.xlsx"),
    ("http://schemas.microsoft.com/office/2006/relationships/xlExternalLinkPath/xlPathMissing", "Mappe1"),
];

const LOOKUPS: [(&str, f64); 6] = [
    (r#"=GETPIVOTDATA("Menge",Bericht!$A$3,"Jahr",2025,"Monat",1)"#, 10.0),
    (r#"=GETPIVOTDATA("Summe von Menge",Bericht!$A$3,"Jahr",A2,"Monat",B2)"#, 20.0),
    (r#"=GETPIVOTDATA("Menge",Bericht!$A$3)"#, 60.0),
    (r#"=GETPIVOTDATA("Wert",Bericht!$H$3,"Region","DE")"#, 5.0),
    (r#"=GETPIVOTDATA("Wert",Bericht!$H$3,"Region","EU")"#, 7.0),
    (r#"=GETPIVOTDATA("Summe von Wert",Bericht!$H$3)"#, 12.0),
];

fn assert_lookups(s: &mut Session, when: &str) {
    for (formula, expected) in LOOKUPS {
        assert_eq!(eval(s, formula), Value::Number(expected), "{when}: {formula}");
    }
    // What the report doesn't show stays an error, never a number.
    for formula in [
        r#"=GETPIVOTDATA("Menge",Bericht!$A$3,"Jahr",2026,"Monat",2)"#,
        r#"=GETPIVOTDATA("Menge",Bericht!$A$3,"Jahr",2025)"#,
        r#"=GETPIVOTDATA("Wert",Bericht!$H$3,"Region","(blank)")"#,
        r#"=GETPIVOTDATA("Wert",Bericht!$H$3,"Land","DE")"#,
    ] {
        assert_eq!(eval(s, formula), Value::Error(CellError::Ref), "{when}: {formula}");
    }
}

#[test]
fn getpivotdata_reads_a_report_stored_with_other_captions_or_an_outside_source() {
    for (link, target) in LINKS {
        let mut s = open(&workbook(link, target));
        assert_lookups(&mut s, "opened");
        // Saved and opened again, without a refresh.
        let saved = gridcraft_engine::io::save_bytes(&s.doc().unwrap().wb, "bericht.xlsx").unwrap();
        assert_lookups(&mut open(&saved), "saved and opened again");
    }
}

#[test]
fn getpivotdata_follows_a_stored_report_moved_by_an_inserted_row() {
    let mut s = open(&workbook(LINKS[0].0, LINKS[0].1));
    let formula = LOOKUPS[3].0;
    assert_eq!(eval(&mut s, formula), Value::Number(5.0));
    s.execute("sheet.activate", json!({"sheet": "Bericht"})).unwrap();
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s.execute("home.insertRows", json!({})).unwrap();
    // The reference in K1 moved with the report, and still finds the same cell.
    let wb = &s.doc().unwrap().wb;
    assert_eq!(wb.sheet(0).unwrap().value(CellRef::parse("K1").unwrap()), Value::Number(5.0));
}

/// `bytes` with `from` replaced by `to` in the part `name`.
fn changed(bytes: &[u8], name: &str, from: &str, to: &str) -> Vec<u8> {
    let mut src = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..src.len() {
        let mut xml = String::new();
        let mut part = src.by_index(i).unwrap();
        part.read_to_string(&mut xml).unwrap();
        let part = part.name().unwrap().into_owned();
        if part == name {
            assert!(xml.contains(from), "{name} has no {from}");
            xml = xml.replace(from, to);
        }
        zip.start_file(part, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn save(s: &Session) -> Vec<u8> {
    gridcraft_engine::io::save_bytes(&s.doc().unwrap().wb, "bericht.xlsx").unwrap()
}

/// Selects `range` of the Bericht sheet and runs `command`.
fn on_report(s: &mut Session, range: &str, command: &str) {
    s.execute("sheet.activate", json!({"sheet": "Bericht"})).unwrap();
    s.execute("selection.set", json!({"range": range})).unwrap();
    s.execute(command, json!({})).unwrap();
}

/// What the report at Bericht!H3 (its header cell now at `at`) shows for a region.
fn region(s: &mut Session, at: &str, name: &str) -> Value {
    eval(s, &format!(r#"=GETPIVOTDATA("Wert",Bericht!{at},"Region","{name}")"#))
}

#[test]
fn a_moved_report_with_an_outside_source_is_saved_at_its_new_place() {
    let (link, target) = LINKS[0];
    // Rows above it, a column left of it, a row between its items, and one of its items deleted.
    for (range, command, header, de) in [
        ("A1:A2", "home.insertRows", "$H$5", Value::Number(5.0)),
        ("F1", "home.insertColumns", "$I$3", Value::Number(5.0)),
        ("H5", "home.insertRows", "$H$3", Value::Number(5.0)),
        ("H4", "home.deleteRows", "$H$3", Value::Error(CellError::Ref)),
    ] {
        let mut s = open(&workbook(link, target));
        on_report(&mut s, range, command);
        // Saved, opened, and once more, when the file already says where the values are.
        for when in ["edited", "saved", "saved twice"] {
            assert_eq!(region(&mut s, header, "DE"), de, "{command} at {range}, {when}");
            assert_eq!(region(&mut s, header, "EU"), Value::Number(7.0), "{command} at {range}, {when}");
            s = open(&save(&s));
        }
        // It moves on from there.
        on_report(&mut s, "A1", "home.insertRows");
        let mut s = open(&save(&s));
        let row: u32 = header[3..].parse().unwrap();
        assert_eq!(region(&mut s, &format!("{}{}", &header[..3], row + 1), "EU"), Value::Number(7.0), "{command} at {range}, moved again");
    }
}

#[test]
fn a_deleted_report_with_an_outside_source_is_not_saved() {
    let mut s = open(&workbook(LINKS[0].0, LINKS[0].1));
    on_report(&mut s, "H1:I1", "home.deleteColumns");
    let saved = save(&s);
    let zip = zip::ZipArchive::new(std::io::Cursor::new(saved.as_slice())).unwrap();
    let pivots: Vec<String> = zip
        .file_names()
        .map(|n| n.unwrap().into_owned())
        .filter(|n| n.contains("pivotTables/pivotTable") || n.contains("pivotCache/pivotCacheDefinition"))
        .collect();
    assert_eq!(pivots.len(), 2, "the other report and its cache: {pivots:?}");
    assert_eq!(eval(&mut open(&saved), LOOKUPS[0].0), Value::Number(10.0));
}

#[test]
fn a_value_field_without_a_name_has_the_usual_caption() {
    let bytes = workbook(LINKS[0].0, LINKS[0].1);
    let table = "xl/pivotTables/pivotTable2.xml";
    for (attrs, caption) in [("", "Sum of Wert"), (r#" subtotal="average""#, "Average of Wert")] {
        let mut s = open(&changed(&bytes, table, r#" name="Summe von Wert""#, attrs));
        assert_eq!(eval(&mut s, &format!(r#"=GETPIVOTDATA("{caption}",Bericht!$H$3,"Region","DE")"#)), Value::Number(5.0));
        assert_eq!(region(&mut s, "$H$3", "DE"), Value::Number(5.0));
    }
}

#[test]
fn a_report_that_lists_a_field_twice_on_an_axis_is_not_read() {
    let twice = r#"<rowFields count="2"><field x="0"/><field x="0"/></rowFields>"#;
    let bytes =
        changed(&workbook(LINKS[0].0, LINKS[0].1), "xl/pivotTables/pivotTable2.xml", r#"<rowFields count="1"><field x="0"/></rowFields>"#, twice);
    assert_eq!(region(&mut open(&bytes), "$H$3", "DE"), Value::Error(CellError::Ref));
}

/// The report at Bericht!H3 with its source on the Daten sheet (E1:H3), a report filter at H1, and
/// two value fields side by side: "Preis" and "Wert".
fn two_values() -> Vec<u8> {
    let bytes = workbook(LINKS[0].0, LINKS[0].1);
    let source: String = [("1", ["Region", "Preis", "Wert", "Art"]), ("2", ["DE", "100", "5", "neu"]), ("3", ["EU", "200", "7", "neu"])]
        .iter()
        .map(|(r, row)| {
            let cells: String = ["E", "F", "G", "H"]
                .iter()
                .zip(row)
                .map(|(c, v)| format!(r#"<c r="{c}{r}" t="{}"><v>{v}</v></c>"#, if v.parse::<f64>().is_ok() { "n" } else { "str" }))
                .collect();
            format!(r#"<row r="{r}">{cells}</row>"#)
        })
        .collect();
    let data = format!(r#"<worksheet xmlns="{MAIN}"><sheetData>{source}</sheetData></worksheet>"#);
    let report = sheet(&[
        (1, &[("H1", "Art"), ("I1", "(Alle)")]),
        (3, &[("H3", "Zeilenbeschriftungen"), ("I3", "Summe von Preis"), ("J3", "Summe von Wert")]),
        (4, &[("H4", "DE"), ("I4", "100"), ("J4", "5")]),
        (5, &[("H5", "EU"), ("I5", "200"), ("J5", "7")]),
        (6, &[("H6", "Gesamtergebnis"), ("I6", "300"), ("J6", "12")]),
    ]);
    let cache = format!(
        r#"<pivotCacheDefinition xmlns="{MAIN}" saveData="0"><cacheSource type="worksheet"><worksheetSource ref="E1:H3" sheet="Daten"/></cacheSource><cacheFields count="4"><cacheField name="Region" numFmtId="0"><sharedItems count="2"><s v="DE"/><s v="EU"/></sharedItems></cacheField><cacheField name="Preis" numFmtId="0"><sharedItems/></cacheField><cacheField name="Wert" numFmtId="0"><sharedItems/></cacheField><cacheField name="Art" numFmtId="0"><sharedItems count="1"><s v="neu"/></sharedItems></cacheField></cacheFields></pivotCacheDefinition>"#
    );
    let table = format!(
        r#"<pivotTableDefinition xmlns="{MAIN}" name="Regionen" cacheId="2" dataCaption="Werte" outline="1" outlineData="1"><location ref="H3:J6" firstHeaderRow="0" firstDataRow="1" firstDataCol="1" rowPageCount="1" colPageCount="1"/><pivotFields count="4"><pivotField axis="axisRow" showAll="0"><items count="3"><item x="0"/><item x="1"/><item t="default"/></items></pivotField><pivotField dataField="1" showAll="0"/><pivotField dataField="1" showAll="0"/><pivotField axis="axisPage" showAll="0"><items count="2"><item x="0"/><item t="default"/></items></pivotField></pivotFields><rowFields count="1"><field x="0"/></rowFields><rowItems count="3"><i><x/></i><i><x v="1"/></i><i t="grand"><x/></i></rowItems><colFields count="1"><field x="-2"/></colFields><colItems count="2"><i><x/></i><i i="1"><x v="1"/></i></colItems><pageFields count="1"><pageField fld="3" hier="-1"/></pageFields><dataFields count="2"><dataField name="Summe von Preis" fld="1" baseField="0" baseItem="0"/><dataField name="Summe von Wert" fld="2" baseField="0" baseItem="0"/></dataFields></pivotTableDefinition>"#
    );
    let whole = |bytes: &[u8], name: &str, xml: &str| {
        let mut old = String::new();
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap().by_name(name).unwrap().read_to_string(&mut old).unwrap();
        changed(bytes, name, &old, xml)
    };
    let bytes = whole(&bytes, "xl/worksheets/sheet1.xml", &data);
    let bytes = whole(&bytes, "xl/worksheets/sheet2.xml", &report);
    let bytes = whole(&bytes, "xl/worksheets/_rels/sheet2.xml.rels", &rels(&[("pivotTable", "../pivotTables/pivotTable2.xml")]));
    let bytes = whole(&bytes, "xl/pivotCache/pivotCacheDefinition2.xml", &cache);
    whole(&bytes, "xl/pivotTables/pivotTable2.xml", &table)
}

#[test]
fn rows_inserted_between_a_report_and_its_filter_do_not_shift_its_saved_values() {
    let mut s = open(&two_values());
    assert_eq!(region(&mut s, "$H$3", "DE"), Value::Number(5.0));
    on_report(&mut s, "A2", "home.insertRows");
    for when in ["edited", "saved", "saved twice"] {
        assert_eq!(region(&mut s, "$H$4", "DE"), Value::Number(5.0), "{when}");
        assert_eq!(region(&mut s, "$H$4", "EU"), Value::Number(7.0), "{when}");
        s = open(&save(&s));
    }
}

#[test]
fn a_value_field_that_lost_its_source_does_not_lend_its_cells_to_the_next() {
    let mut s = open(&two_values());
    s.execute("cell.set", json!({"cell": "Daten!F1", "input": "Kosten"})).unwrap();
    let mut s = open(&save(&s));
    // "Summe von Preis" isn't saved, its source being gone; "Summe von Wert" keeps its own cells.
    assert_eq!(eval(&mut s, r#"=GETPIVOTDATA("Summe von Wert",Bericht!$H$3,"Region","DE")"#), Value::Number(5.0));
    assert_eq!(eval(&mut s, r#"=GETPIVOTDATA("Summe von Preis",Bericht!$H$3,"Region","DE")"#), Value::Error(CellError::Ref));
}

#[test]
fn cells_inserted_or_deleted_beside_a_report_with_an_outside_source_move_it_whole() {
    let (link, target) = LINKS[0];
    for (range, command, shift, header, de) in [
        ("H1:I1", "home.insertCells", "down", "$H$4", Value::Number(5.0)),
        ("G3:G7", "home.insertCells", "right", "$I$3", Value::Number(5.0)),
        ("H1:I1", "home.deleteCells", "up", "$H$2", Value::Number(5.0)),
        ("H5:I5", "home.insertCells", "down", "$H$3", Value::Number(5.0)),
        ("H4:I4", "home.deleteCells", "up", "$H$3", Value::Error(CellError::Ref)),
    ] {
        let mut s = open(&workbook(link, target));
        s.execute("sheet.activate", json!({"sheet": "Bericht"})).unwrap();
        s.execute("selection.set", json!({"range": range})).unwrap();
        s.execute(command, json!({"shift": shift})).unwrap();
        for when in ["edited", "saved"] {
            assert_eq!(region(&mut s, header, "DE"), de, "{command} {shift} at {range}, {when}");
            assert_eq!(region(&mut s, header, "EU"), Value::Number(7.0), "{command} {shift} at {range}, {when}");
            s = open(&save(&s));
        }
    }
}

#[test]
fn cells_are_not_shifted_through_part_of_a_report_with_an_outside_source() {
    for (range, command, params) in [
        ("H5", "home.insertCells", json!({"shift": "down"})),
        ("I1", "home.deleteCells", json!({"shift": "up"})),
        ("H4", "home.insertCells", json!({"shift": "right"})),
        ("I1:I2", "insert.table", json!({"header": false})),
    ] {
        let mut s = open(&workbook(LINKS[0].0, LINKS[0].1));
        s.execute("sheet.activate", json!({"sheet": "Bericht"})).unwrap();
        s.execute("selection.set", json!({"range": range})).unwrap();
        let said = s.execute(command, params).unwrap_err().to_string();
        assert!(said.contains("PivotTable"), "{command} at {range}: {said}");
        assert_eq!(region(&mut s, "$H$3", "DE"), Value::Number(5.0));
    }
}

#[test]
fn a_report_with_an_outside_source_goes_with_its_moved_columns() {
    let mut s = open(&workbook(LINKS[0].0, LINKS[0].1));
    s.execute("sheet.activate", json!({"sheet": "Bericht"})).unwrap();
    s.execute("sheet.moveColumns", json!({"cols": "H:I", "before": 12})).unwrap();
    for when in ["moved", "saved"] {
        assert_eq!(region(&mut s, "$K$3", "DE"), Value::Number(5.0), "{when}");
        assert_eq!(region(&mut s, "$K$3", "EU"), Value::Number(7.0), "{when}");
        s = open(&save(&s));
    }
}

#[test]
fn a_copied_sheet_has_only_the_cells_of_a_report_with_an_outside_source() {
    let mut s = open(&workbook(LINKS[0].0, LINKS[0].1));
    s.execute("sheet.move", json!({"sheet": "Bericht", "to": 2, "copy": true})).unwrap();
    let kept: Vec<usize> = s.doc().unwrap().wb.sheets.iter().map(|sh| sh.kept_pivots.len()).collect();
    assert_eq!((kept.len(), kept.iter().sum::<usize>()), (3, 1), "{kept:?}");
    assert_eq!(region(&mut open(&save(&s)), "$H$3", "DE"), Value::Number(5.0));
}

#[test]
fn a_stored_report_is_still_one_after_a_json_round_trip() {
    let s = open(&workbook(LINKS[0].0, LINKS[0].1));
    let json = serde_json::to_string(&s.doc().unwrap().wb).unwrap();
    let wb: gridcraft_engine::model::Workbook = serde_json::from_str(&json).unwrap();
    let saved = gridcraft_engine::io::save_bytes(&wb, "bericht.xlsx").unwrap();
    assert_eq!(eval(&mut open(&saved), LOOKUPS[2].0), LOOKUPS[2].1.into());
}

/// Runs `command` on the Bericht sheet with `range` selected; what it said when it was refused.
fn shift(s: &mut Session, range: &str, command: &str, params: serde_json::Value) -> Result<(), String> {
    s.execute("sheet.activate", json!({"sheet": "Bericht"})).unwrap();
    s.execute("selection.set", json!({"range": range})).unwrap();
    s.execute(command, params).map(|_| ()).map_err(|e| e.to_string())
}

#[test]
fn cells_inserted_or_deleted_beside_an_editable_stored_report_move_it_whole() {
    for (range, command, way, header) in [
        ("H1:J1", "home.insertCells", "down", "$H$4"),
        ("G1:G6", "home.insertCells", "right", "$I$3"),
        ("H2:J2", "home.deleteCells", "up", "$H$2"),
        ("H5:J5", "home.insertCells", "down", "$H$3"),
    ] {
        let mut s = open(&two_values());
        shift(&mut s, range, command, json!({"shift": way})).unwrap();
        for when in ["edited", "saved"] {
            assert_eq!(region(&mut s, header, "DE"), Value::Number(5.0), "{command} {way} at {range}, {when}");
            assert_eq!(region(&mut s, header, "EU"), Value::Number(7.0), "{command} {way} at {range}, {when}");
            s = open(&save(&s));
        }
    }
    for (range, command, way) in [("H4:I4", "home.insertCells", "down"), ("J1", "home.deleteCells", "up"), ("H4", "home.insertCells", "right")] {
        let mut s = open(&two_values());
        let said = shift(&mut s, range, command, json!({"shift": way})).unwrap_err();
        assert!(said.contains("PivotTable"), "{command} at {range}: {said}");
        assert_eq!(region(&mut s, "$H$3", "EU"), Value::Number(7.0));
    }
}

#[test]
fn columns_are_moved_with_a_whole_report_or_none_of_it() {
    // Bericht!A3:E6 is an editable report, H3:I7 one with an outside source.
    for (cols, before) in [("I:I", 12), ("H:H", 1), ("A:B", 12), ("E:H", 12)] {
        let mut s = open(&workbook(LINKS[0].0, LINKS[0].1));
        let said = shift(&mut s, "A1", "sheet.moveColumns", json!({"cols": cols, "before": before})).unwrap_err();
        assert!(said.contains("PivotTable"), "{cols}: {said}");
        assert_lookups(&mut s, cols);
    }
    let mut s = open(&workbook(LINKS[0].0, LINKS[0].1));
    shift(&mut s, "A1", "sheet.moveColumns", json!({"cols": "A:E", "before": 12})).unwrap();
    for when in ["moved", "saved"] {
        assert_eq!(eval(&mut s, r#"=GETPIVOTDATA("Menge",Bericht!$H$3,"Jahr",2025,"Monat",1)"#), Value::Number(10.0), "{when}");
        assert_eq!(region(&mut s, "$C$3", "EU"), Value::Number(7.0), "{when}");
        s = open(&save(&s));
    }
}

#[test]
fn a_report_keeps_its_filter_cells_however_far_above_it_they_are() {
    let at_filter = |s: &mut Session| eval(s, r#"=GETPIVOTDATA("Wert",Bericht!$H$1,"Region","DE")"#);
    for (command, refreshed) in [("home.insertRows", false), ("home.insertRows", true), ("home.deleteRows", false)] {
        let mut s = open(&two_values());
        if refreshed {
            shift(&mut s, "H3", "pivot.refresh", json!({})).unwrap();
        }
        on_report(&mut s, "A2", command);
        for when in ["edited", "saved", "saved twice"] {
            assert_eq!(at_filter(&mut s), Value::Number(5.0), "{command}, refreshed: {refreshed}, {when}");
            s = open(&save(&s));
        }
    }
}

#[test]
fn a_moved_part_that_was_utf_16_says_it_is_utf_8() {
    let name = "xl/pivotTables/pivotTable2.xml";
    let mut src = zip::ZipArchive::new(std::io::Cursor::new(workbook(LINKS[0].0, LINKS[0].1))).unwrap();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..src.len() {
        let mut part = src.by_index(i).unwrap();
        let mut bytes = Vec::new();
        part.read_to_end(&mut bytes).unwrap();
        let part = part.name().unwrap().into_owned();
        if part == name {
            let xml = format!(r#"<?xml version="1.0" encoding="UTF-16"?>{}"#, String::from_utf8(bytes).unwrap());
            bytes = [0xFEFF].into_iter().chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        }
        zip.start_file(part, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    let mut s = open(&zip.finish().unwrap().into_inner());
    on_report(&mut s, "A1", "home.insertRows");
    let saved = save(&s);
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(saved.as_slice())).unwrap();
    let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).filter(|n| n.contains("pivotTables/pivotTable")).collect();
    let parts: Vec<String> = names
        .iter()
        .map(|n| {
            let mut xml = String::new();
            zip.by_name(n).unwrap().read_to_string(&mut xml).unwrap();
            xml
        })
        .collect();
    let part = parts.iter().find(|xml| xml.contains(r#"name="Regionen""#)).unwrap();
    assert!(part.starts_with("<?xml ") && part.contains(r#"encoding="UTF-8""#) && !part.contains("UTF-16"), "{part}");
    assert_eq!(region(&mut open(&saved), "$H$4", "DE"), Value::Number(5.0));
}

#[test]
fn a_moved_report_finds_formatted_numbers_by_value_and_by_label_after_saving() {
    // Two years, the label each shows, and what the report has for them. In `yyyy`, the second
    // shows the first one's number.
    for (format, years, labels) in [("yyyy", ["2023", "45000"], ["1905", "2023"]), ("#,##0", ["2023", "45000"], ["2,023", "45,000"])] {
        let mut s = open(&workbook(LINKS[0].0, LINKS[0].1));
        s.execute("sheet.activate", json!({"sheet": "Daten"})).unwrap();
        for (cell, year) in [("A2", years[0]), ("A3", years[0]), ("A4", years[1])] {
            s.execute("cell.set", json!({"cell": cell, "input": year})).unwrap();
        }
        s.execute("selection.set", json!({"range": "A2:A4"})).unwrap();
        s.execute("home.numberFormat", json!({"format": format})).unwrap();
        shift(&mut s, "A3", "pivot.refresh", json!({})).unwrap();
        on_report(&mut s, "A5", "home.insertRows");
        for when in ["edited", "saved", "saved twice"] {
            for (year, label, want) in [(years[0], labels[0], 10.0), (years[1], labels[1], 30.0)] {
                for item in [year.to_string(), format!("\"{label}\"")] {
                    let found = eval(&mut s, &format!(r#"=GETPIVOTDATA("Menge",Bericht!$A$3,"Monat",1,"Jahr",{item})"#));
                    assert_eq!(found, Value::Number(want), "{format}, {item}, {when}");
                }
            }
            s = open(&save(&s));
        }
    }
}

const EDITABLE: &str = r#"=GETPIVOTDATA("Menge",Bericht!$A$3,"Jahr",2025,"Monat",1)"#;

/// Cuts `range` of the Bericht sheet and pastes it at `at` of `sheet`.
fn cut_to(s: &mut Session, range: &str, sheet: &str, at: &str) -> Result<(), String> {
    shift(s, range, "edit.cut", json!({})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "all", "at": at, "sheet": sheet})).map(|_| ()).map_err(|e| e.to_string())
}

#[test]
fn a_report_goes_with_its_cut_or_dragged_cells() {
    for (range, at, formula, moved, want) in [
        ("H3:I7", "M3", r#"=GETPIVOTDATA("Wert",Bericht!$H$3,"Region","DE")"#, ("$H$3", "$M$3"), 5.0),
        ("A3:E6", "A20", EDITABLE, ("$A$3", "$A$20"), 10.0),
        // One place overlaps the other, and the block has cells around the report.
        ("G2:J8", "H4", r#"=GETPIVOTDATA("Wert",Bericht!$H$3,"Region","DE")"#, ("$H$3", "$I$5"), 5.0),
    ] {
        for drag in [false, true] {
            let mut s = open(&workbook(LINKS[0].0, LINKS[0].1));
            if drag {
                s.execute("range.move", json!({"range": format!("Bericht!{range}"), "to": at, "sheet": "Bericht", "overwrite": true})).unwrap();
            } else {
                cut_to(&mut s, range, "Bericht", at).unwrap();
            }
            // The place it left is used for something else.
            let left = if range == "A3:E6" { "Bericht!B6" } else { "Bericht!H3" };
            s.execute("cell.set", json!({"cell": left, "input": "999"})).unwrap();
            for when in ["moved", "saved", "saved twice"] {
                let there = eval(&mut s, &formula.replace(moved.0, moved.1));
                assert_eq!(there, Value::Number(want), "{range}, dragged: {drag}, {when}");
                assert_eq!(eval(&mut s, formula), Value::Error(CellError::Ref), "{range}, dragged: {drag}, {when}");
                s = open(&save(&s));
            }
        }
    }
}

#[test]
fn a_formula_follows_the_report_it_reads_when_that_is_cut_and_undo_brings_it_back() {
    let mut s = open(&workbook(LINKS[0].0, LINKS[0].1));
    s.execute("cell.set", json!({"cell": "Daten!H1", "input": EDITABLE})).unwrap();
    let shown = |s: &Session| s.doc().unwrap().wb.sheet(0).unwrap().value(CellRef::parse("H1").unwrap());
    cut_to(&mut s, "A3:E6", "Bericht", "A20").unwrap();
    assert_eq!(shown(&s), Value::Number(10.0));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!((shown(&s), eval(&mut s, EDITABLE)), (Value::Number(10.0), Value::Number(10.0)));
}

#[test]
fn cut_cells_do_not_take_part_of_a_report_or_put_it_where_it_cannot_be() {
    for (range, sheet, at) in [("H4:I4", "Bericht", "M4"), ("H3:I7", "Daten", "M3"), ("H3:I7", "Bericht", "D5"), ("A3:E6", "Daten", "A20")] {
        let mut s = open(&workbook(LINKS[0].0, LINKS[0].1));
        let said = cut_to(&mut s, range, sheet, at).unwrap_err();
        assert!(said.contains("PivotTable"), "{range} to {sheet}!{at}: {said}");
        assert_eq!(region(&mut s, "$H$3", "DE"), Value::Number(5.0));
        assert_eq!(eval(&mut s, EDITABLE), Value::Number(10.0));
    }
}
