//! GETPIVOTDATA on reports a German-language spreadsheet program stored: their fixed captions
//! ("Gesamtergebnis", "(Leer)") and header cells aren't the ones GridCraft writes, and one report's
//! source is in another workbook. The workbook is built here, in code, with invented data.

use std::io::Write as _;

use gridcraft_engine::Session;
use gridcraft_engine::core::Value;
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
    wb.sheet(0).unwrap().value(gridcraft_engine::core::CellRef::parse("K1").unwrap())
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
        assert!(matches!(eval(s, formula), Value::Error(_)), "{when}: {formula}");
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
    assert_eq!(wb.sheet(0).unwrap().value(gridcraft_engine::core::CellRef::parse("K1").unwrap()), Value::Number(5.0));
}
