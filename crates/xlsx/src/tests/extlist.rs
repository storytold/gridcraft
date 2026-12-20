//! Workbook and sheet extensions (`<extLst>`) kept on save. Packages are built in code.

use std::io::Read;

use super::{CT, ROOT_RELS, make_zip};
use crate::{read_xlsx, write_xlsx};

const NS_MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const NS_X15: &str = "http://schemas.microsoft.com/office/spreadsheetml/2010/11/main";
const NS_MX: &str = "http://schemas.microsoft.com/office/mac/excel/2008/main";

const CALC: &str = r#"<ext uri="{B58B0392-4F1F-4190-BB64-5DF3571DCE5F}" xmlns:xcalcf="http://schemas.microsoft.com/office/spreadsheetml/2018/calcfeatures"><xcalcf:calcFeatures><xcalcf:feature name="microsoft.com:RD"/></xcalcf:calcFeatures></ext>"#;
const X14_WB: &str = r#"<ext uri="{79F54976-1DA5-4618-B147-4CDE4B953A38}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:workbookPr defaultImageDpi="220"/></ext>"#;
const X15_WB: &str = r#"<ext uri="{140A7094-0E35-4892-8432-C4D2E57EDEB5}" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2010/11/main"><x15:workbookPr chartTrackingRefBase="1"/></ext>"#;
const XLWCV: &str = r#"<ext uri="{D14903EA-33C4-47F7-8F05-3474C54BE107}" xmlns:xlwcv="http://schemas.microsoft.com/office/spreadsheetml/2024/workbookCompatibilityVersion"><xlwcv:version setVersion="1"/></ext>"#;
const ARCH_ID: &str = r#"<ext uri="{7523E5D3-25F3-A5E0-1632-64F254C22452}" xmlns:mx="http://schemas.microsoft.com/office/mac/excel/2008/main"><mx:ArchID Flags="2"/></ext>"#;
const DATA_MODEL: &str = r#"<ext uri="{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2010/11/main"><x15:dataModel><x15:modelTables><x15:modelTable id="T" name="T" connection="C"/></x15:modelTables></x15:dataModel></ext>"#;
const PLV: &str = r#"<ext uri="{64002731-A6B0-56B0-2670-7721B7C09600}" xmlns:mx="http://schemas.microsoft.com/office/mac/excel/2008/main"><mx:PLV Mode="1" OnePage="0" WScale="0"/></ext>"#;

/// A workbook whose `<extLst>` holds the kept extensions, interleaved with ones that point at
/// other content (the data model, Google Sheets custom data); sheet "A" has a sparkline, Mac page
/// layout settings and a web extension reference.
fn package() -> Vec<u8> {
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><fileVersion appName="xl" lastEdited="7" lowestEdited="7" rupBuild="27328"/><workbookPr/><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets><calcPr calcId="191029"/><extLst>{X14_WB}<ext uri="{{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}}" xmlns:x15="{NS_X15}"><x15:dataModel><x15:modelTables><x15:modelTable id="T" name="T" connection="C"/></x15:modelTables></x15:dataModel></ext>{X15_WB}{CALC}<ext uri="GOOGLESHEETSCUSTOMDATAVERSION2"><go:sheetsCustomData xmlns:go="http://customooxmlschemas.google.com/" r:id="rId9" roundtripDataChecksum="x"/></ext>{XLWCV}{ARCH_ID}</extLst></workbook>"#
    );
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>2</v></c></row></sheetData><extLst><ext uri="{{05C60535-1F16-4fd2-B633-F4F36F0B64E0}}" xmlns:x14="{NS_X14}"><x14:sparklineGroups xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><x14:sparklineGroup><x14:colorSeries rgb="FF376092"/><x14:sparklines><x14:sparkline><xm:f>A!A1:B1</xm:f><xm:sqref>C1</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup></x14:sparklineGroups></ext><ext uri="{{64002731-A6B0-56B0-2670-7721B7C09600}}" xmlns:mx="{NS_MX}"><mx:PLV Mode="1" OnePage="0" WScale="0"/></ext><ext uri="{{F7C9EE02-42E1-4005-9D12-6889AFFD525C}}" xmlns:x15="{NS_X15}"><x15:webExtensions><x15:webExtension appRef="{{00000000-0000-0000-0000-000000000000}}"/></x15:webExtensions></ext></extLst></worksheet>"#
    );
    let rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_R}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
    );
    make_zip(&[
        ("[Content_Types].xml", CT.as_bytes()),
        ("_rels/.rels", ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ])
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

/// The `<extLst>…</extLst>` of a part.
fn ext_lst(xml: &str) -> &str {
    let a = xml.find("<extLst>").unwrap_or_else(|| panic!("no extLst: {xml}"));
    let b = xml.find("</extLst>").unwrap();
    &xml[a..b + "</extLst>".len()]
}

#[test]
fn sparkline_group_members_and_display_settings_survive_xlsx_save() {
    // Handwritten x14 extension using MS-XLSX CT_SparklineGroup.
    let grouped = r#"minAxisType="group" maxAxisType="group" displayEmptyCellsAs="gap" markers="1""#;
    let zero = r#"type="column" displayEmptyCellsAs="zero" displayHidden="0""#;
    let hidden = r#"minAxisType="custom" manualMin="-2.5" maxAxisType="custom" manualMax="12" displayHidden="1""#;
    let default = r#"displayEmptyCellsAs="gap""#;
    let custom_min = r#"minAxisType="custom" maxAxisType="individual""#;
    let custom_max = r#"minAxisType="individual" maxAxisType="custom""#;
    let groups = [
        (grouped, &[2, 3][..]),
        (grouped, &[4][..]),
        (zero, &[5][..]),
        (hidden, &[6][..]),
        (default, &[7][..]),
        (custom_min, &[8][..]),
        (custom_max, &[9][..]),
    ];
    let mut nodes = String::new();
    use std::fmt::Write as _;
    for (attrs, rows) in groups {
        write!(nodes, r#"<x14:sparklineGroup {attrs}><x14:colorSeries rgb="FF376092"/><x14:sparklines>"#).unwrap();
        for row in rows {
            write!(nodes, "<x14:sparkline><xm:f>Data!A{row}:D{row}</xm:f><xm:sqref>E{row}</xm:sqref></x14:sparkline>").unwrap();
        }
        nodes.push_str("</x14:sparklines></x14:sparklineGroup>");
    }
    let body = format!(
        r#"<cols><col min="2" max="2" hidden="1"/></cols><sheetData><row r="2"><c r="A2"><f>1+2</f><v>3</v></c></row></sheetData>
           <extLst><ext uri="{{05C60535-1F16-4fd2-B633-F4F36F0B64E0}}" xmlns:x14="{NS_X14}"><x14:sparklineGroups xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main">{nodes}</x14:sparklineGroups></ext></extLst>"#
    );
    let (wb, _) = read_xlsx(&super::minimal(&body, &[], "", "")).unwrap();
    let saved = write_xlsx(&wb).unwrap();
    let xml = part(&saved, "xl/worksheets/sheet1.xml");
    let root = crate::xml::parse(xml.as_bytes()).unwrap();
    let saved_groups: Vec<_> = root.path(&["extLst", "ext", "sparklineGroups"]).unwrap().kids("sparklineGroup").collect();
    assert_eq!(saved_groups.len(), groups.len(), "{xml}");
    let sorted_attrs = |node: &crate::xml::El| {
        let mut attrs = node.attrs.clone();
        attrs.sort_unstable();
        attrs
    };
    for (i, (expected, rows)) in groups.into_iter().enumerate() {
        let group = saved_groups[i];
        let parsed = crate::xml::parse(format!("<sparklineGroup {expected}/>").as_bytes()).unwrap();
        assert_eq!(sorted_attrs(group), sorted_attrs(&parsed));
        assert_eq!(group.child("colorSeries").unwrap().attr("rgb"), Some("FF376092"));
        let points: Vec<_> = group.child("sparklines").unwrap().kids("sparkline").collect();
        assert_eq!(points.len(), rows.len());
        for (point, row) in points.into_iter().zip(rows) {
            assert_eq!(point.child("sqref").unwrap().text, format!("E{row}"));
            assert_eq!(point.child("f").unwrap().text, format!("Data!A{row}:D{row}"));
        }
    }
    let (back, _) = read_xlsx(&saved).unwrap();
    let sheet = back.sheet(0).unwrap();
    assert_eq!(sheet.sparklines, wb.sheet(0).unwrap().sparklines);
    assert!(sheet.is_col_hidden(1));
    let cell = gridcraft_core::CellRef::new(1, 0);
    assert_eq!(sheet.cell(cell).unwrap().formula.as_ref().unwrap().text, "1+2");
    assert_eq!(sheet.value(cell), gridcraft_core::Value::number(3.0));
}

#[test]
fn self_contained_extensions_survive_saves_in_source_order() {
    let (wb, report) = read_xlsx(&package()).unwrap();
    let w = report.warnings.iter().find(|w| w.starts_with("the workbook:")).unwrap_or_else(|| panic!("{:?}", report.warnings));
    // The data model's extension names no other part GridCraft rewrites: it is kept verbatim, so
    // only the Google Sheets custom data (whose `r:id` is renumbered) is reported as dropped.
    assert!(
        w.contains("1 Excel extension") && w.contains("GOOGLESHEETSCUSTOMDATAVERSION2") && !w.contains("{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}"),
        "{w}"
    );
    let s = report.warnings.iter().find(|w| w.starts_with("sheet \"A\":")).unwrap_or_else(|| panic!("{:?}", report.warnings));
    assert!(s.contains("1 Excel extension ") && s.contains("{F7C9EE02-42E1-4005-9D12-6889AFFD525C}"), "{s}");
    // Twice: what was kept on the first save is read back and kept again.
    let first = write_xlsx(&wb).unwrap();
    let (again, report) = read_xlsx(&first).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("Excel extension")), "{:?}", report.warnings);
    for saved in [first, write_xlsx(&again).unwrap()] {
        let book = part(&saved, "xl/workbook.xml");
        assert_eq!(ext_lst(&book), format!("<extLst>{X14_WB}{DATA_MODEL}{X15_WB}{CALC}{XLWCV}{ARCH_ID}</extLst>"));
        assert!(book.ends_with("</extLst></workbook>"), "{book}");
        let sheet = part(&saved, "xl/worksheets/sheet1.xml");
        let list = ext_lst(&sheet);
        // The sparkline written by the sheet writer once, then the kept page layout settings once.
        assert_eq!(list.matches("{05C60535-1F16-4fd2-B633-F4F36F0B64E0}").count(), 1, "{list}");
        assert_eq!(list.matches("{64002731-A6B0-56B0-2670-7721B7C09600}").count(), 1, "{list}");
        assert!(list.ends_with(&format!("{PLV}</extLst>")), "{list}");
        assert!(!list.contains("webExtension"), "{list}");
        crate::xml::parse(sheet.as_bytes()).unwrap();
        crate::xml::parse(book.as_bytes()).unwrap();
    }
}

/// A one-sheet package whose workbook part is `workbook`.
fn book_package(workbook: &str) -> Vec<u8> {
    let sheet = format!(r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}"><sheetData/></worksheet>"#);
    let rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_R}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
    );
    make_zip(&[
        ("[Content_Types].xml", CT.as_bytes()),
        ("_rels/.rels", ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ])
}

#[test]
fn a_data_model_name_with_a_colon_binds_no_invalid_prefix() {
    // A model table's name is free text. `FY 2024: Sales` puts a colon after a space inside an
    // attribute value; reading it as a prefix bound `xmlns:2024`, which is not a legal XML name
    // and corrupted the saved workbook part.
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}" xmlns:x15="{NS_X15}"><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets><extLst><ext uri="{{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}}"><x15:dataModel><x15:modelTables><x15:modelTable id="T" name="FY 2024: Sales" connection="C"/></x15:modelTables></x15:dataModel></ext></extLst></workbook>"#
    );
    let (wb, report) = read_xlsx(&book_package(&workbook)).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("FCE2AD5D")), "{:?}", report.warnings);
    let book = part(&write_xlsx(&wb).unwrap(), "xl/workbook.xml");
    crate::xml::parse(book.as_bytes()).expect("the kept extension stays well-formed");
    assert!(!book.contains("xmlns:2024"), "{book}");
    assert!(book.contains(r#"name="FY 2024: Sales""#), "the name is kept verbatim: {book}");
}

#[test]
fn a_self_closing_extension_before_the_data_model_is_not_part_of_it() {
    // The first `<ext/>` holds nothing; the data model's fragment must not start there, or the
    // missing root binding is inserted on the empty one and both extensions ride along.
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}" xmlns:x15="{NS_X15}"><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets><extLst><ext uri="{{7523E5D3-25F3-A5E0-1632-64F254C22452}}"/><ext uri="{{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}}"><x15:dataModel><x15:modelTables><x15:modelTable id="T" name="T" connection="C"/></x15:modelTables></x15:dataModel></ext></extLst></workbook>"#
    );
    let (wb, report) = read_xlsx(&book_package(&workbook)).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("{7523E5D3")), "{:?}", report.warnings);
    let book = part(&write_xlsx(&wb).unwrap(), "xl/workbook.xml");
    let list = ext_lst(&book);
    assert!(!list.contains("{7523E5D3"), "the empty extension must not ride along: {list}");
    assert_eq!(list.matches("<x15:dataModel").count(), 1, "{list}");
    assert!(
        list.contains(&format!(r#"<ext xmlns:x15="{NS_X15}" uri="{{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}}">"#)),
        "the binding goes on the data model's own element: {list}"
    );
    crate::xml::parse(book.as_bytes()).unwrap();
}

#[test]
fn a_commented_out_data_model_extension_is_not_the_one_kept() {
    // A comment can hold an `<ext>` with a dataModel child as text. The parsed tree never sees
    // it, so the kept declaration must come from the real element, not from raw markup search.
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}" xmlns:x15="{NS_X15}"><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets><extLst><!-- <ext uri="{{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}}"><x15:dataModel><x15:modelTables><x15:modelTable id="X" name="from-comment" connection="C"/></x15:modelTables></x15:dataModel></ext> --><ext uri="{{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}}"><x15:dataModel><x15:modelTables><x15:modelTable id="T" name="T" connection="C"/></x15:modelTables></x15:dataModel></ext></extLst></workbook>"#
    );
    let (wb, report) = read_xlsx(&book_package(&workbook)).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("FCE2AD5D")), "{:?}", report.warnings);
    let book = part(&write_xlsx(&wb).unwrap(), "xl/workbook.xml");
    let list = ext_lst(&book);
    assert_eq!(list.matches("<x15:dataModel").count(), 1, "{list}");
    assert!(list.contains(r#"name="T""#), "the real declaration is kept: {list}");
    assert!(!list.contains("from-comment"), "the comment's text is not markup: {list}");
    crate::xml::parse(book.as_bytes()).expect("the kept extension stays well-formed");
}

#[test]
fn the_reserved_xml_prefix_is_not_declared_on_the_kept_declaration() {
    // `xml:space` uses the `xml` prefix, which the XML recommendation binds to its reserved URI.
    // Rebinding it to the x15 fallback would make the saved workbook not namespace-well-formed.
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets><extLst><ext uri="{{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}}" xmlns:x15="{NS_X15}"><x15:dataModel xml:space="preserve"><x15:modelTables><x15:modelTable id="T" name="T" connection="C"/></x15:modelTables></x15:dataModel></ext></extLst></workbook>"#
    );
    let (wb, report) = read_xlsx(&book_package(&workbook)).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("FCE2AD5D")), "{:?}", report.warnings);
    let book = part(&write_xlsx(&wb).unwrap(), "xl/workbook.xml");
    assert!(!book.contains("xmlns:xml"), "the reserved prefix is never rebound: {book}");
    assert!(book.contains(r#"xml:space="preserve""#), "the attribute is kept: {book}");
    crate::xml::parse(book.as_bytes()).expect("the kept extension stays well-formed");
}

#[test]
fn a_vendor_data_model_child_is_not_the_declaration() {
    // A vendor extension with a direct `dataModel` child of its own sits before the real one.
    // The kept fragment must be the x15 declaration at the data model's own URI — not the
    // vendor's text stored under both URIs while the real declaration goes missing.
    let vendor = "{10000000-0000-0000-0000-000000000000}";
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}" xmlns:x15="{NS_X15}"><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets><extLst><ext uri="{vendor}" xmlns:vendor="urn:vendor"><vendor:dataModel vendor:flag="1"/></ext><ext uri="{{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}}"><x15:dataModel><x15:modelTables><x15:modelTable id="T" name="T" connection="C"/></x15:modelTables></x15:dataModel></ext></extLst></workbook>"#
    );
    let (wb, report) = read_xlsx(&book_package(&workbook)).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains(vendor) && w.contains("dropped")), "{:?}", report.warnings);
    let book = part(&write_xlsx(&wb).unwrap(), "xl/workbook.xml");
    let list = ext_lst(&book);
    assert_eq!(list.matches("<x15:dataModel").count(), 1, "{list}");
    assert!(list.contains(r#"name="T""#), "the real declaration is kept: {list}");
    assert!(!list.contains("vendor:dataModel"), "the vendor's text is not markup: {list}");
    crate::xml::parse(book.as_bytes()).expect("the kept extension stays well-formed");
}

#[test]
fn a_declaration_beyond_the_event_readers_attribute_cap_is_kept() {
    // The workbook parser accepts a root with more namespace declarations than the extraction
    // reader's per-tag attribute cap (1,024). A workbook at that size must not lose the
    // declaration it kept while the model part itself stays.
    let decls = (0..1025).map(|i| format!(r#" xmlns:d{i}="urn:d{i}""#)).collect::<String>();
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}" xmlns:x15="{NS_X15}"{decls}><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets><extLst><ext uri="{{FCE2AD5D-F65C-4FA6-A056-5C36A1767C68}}"><x15:dataModel><x15:modelTables><x15:modelTable id="T" name="T" connection="C"/></x15:modelTables></x15:dataModel></ext></extLst></workbook>"#
    );
    let (wb, report) = read_xlsx(&book_package(&workbook)).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("FCE2AD5D")), "{:?}", report.warnings);
    let book = part(&write_xlsx(&wb).unwrap(), "xl/workbook.xml");
    assert!(book.contains("<x15:dataModel"), "the declaration is kept: {}", &book[..book.len().min(400)]);
    crate::xml::parse(book.as_bytes()).expect("the saved workbook stays well-formed");
}

#[test]
fn a_sheet_with_only_kept_extensions_gets_an_ext_list() {
    let sheet = format!(r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}"><sheetData/><extLst>{PLV}</extLst></worksheet>"#);
    let rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_R}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
    );
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let bytes = make_zip(&[
        ("[Content_Types].xml", CT.as_bytes()),
        ("_rels/.rels", ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ]);
    let (wb, report) = read_xlsx(&bytes).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("Excel extension")), "{:?}", report.warnings);
    let saved = write_xlsx(&wb).unwrap();
    assert!(part(&saved, "xl/worksheets/sheet1.xml").ends_with(&format!("<extLst>{PLV}</extLst></worksheet>")));
    // No extension on the workbook: none written.
    assert!(!part(&saved, "xl/workbook.xml").contains("extLst"));
}

#[test]
fn a_modelled_extension_with_an_unmodelled_child_is_reported_dropped() {
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}"><sheetData/><extLst><ext uri="{{05C60535-1F16-4fd2-B633-F4F36F0B64E0}}" xmlns:x14="{NS_X14}"><x14:sparklineGroups/><x14:unknownThing/></ext></extLst></worksheet>"#
    );
    let rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_R}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
    );
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let bytes = make_zip(&[
        ("[Content_Types].xml", CT.as_bytes()),
        ("_rels/.rels", ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ]);
    let (_, report) = read_xlsx(&bytes).unwrap();
    let w = report.warnings.iter().find(|w| w.starts_with("sheet \"A\":")).unwrap_or_else(|| panic!("{:?}", report.warnings));
    assert!(w.contains("{05C60535-1F16-4fd2-B633-F4F36F0B64E0}"), "{w}");
}

#[test]
fn libreoffice_reference_string_syntax_round_trips_separately_from_ref_mode() {
    use gridcraft_core::CellRef;
    use gridcraft_model::IndirectReferenceSyntax::{CalcA1, CalcA1ExcelA1, ExcelA1, ExcelR1C1, Unspecified};

    const URI: &str = "{7626C862-2A13-11E5-B345-FEFF819CDC9F}";
    const LOEXT: &str = "http://schemas.libreoffice.org/";
    // Synthetic workbook from the reported format and an independently reproduced Calc save.
    const SHEET: &str = r#"<sheetData><row r="1"><c r="A1"><v>41</v></c>
        <c r="B1"><f>INDIRECT("R1C1")</f></c><c r="C1"><f>INDIRECT("R1C1",FALSE())</f></c>
        <c r="D1"><f>INDIRECT("A1",TRUE())</f></c><c r="E1"><f>INDIRECT("A1")</f></c></row></sheetData>"#;

    for (namespace, syntax, mode, setting) in [
        (LOEXT, Some("ExcelR1C1"), "A1", Some(ExcelR1C1)),
        (LOEXT, Some("ExcelA1"), "R1C1", Some(ExcelA1)),
        (LOEXT, Some("CalcA1"), "R1C1", Some(CalcA1)),
        (LOEXT, Some("CalcA1ExcelA1"), "A1", Some(CalcA1ExcelA1)),
        (LOEXT, Some("Unspecified"), "A1", Some(Unspecified)),
        (LOEXT, Some("Unknown"), "A1", None),
        (LOEXT, None, "A1", None),
        ("urn:unrelated", Some("ExcelR1C1"), "A1", None),
    ] {
        // The producer namespace may be declared on an ancestor and use any prefix.
        let ext = syntax.map_or_else(String::new, |syntax| {
            format!(r#"<extLst xmlns:vendor="{namespace}"><ext uri="{URI}"><vendor:extCalcPr stringRefSyntax="{syntax}"/></ext></extLst>"#)
        });
        let extras = format!(r#"<calcPr refMode="{mode}"/>{ext}"#);
        let (wb, report) = read_xlsx(&super::minimal(SHEET, &[], "", &extras)).unwrap();
        assert_eq!(wb.calc.r1c1, mode == "R1C1");
        assert_eq!(wb.calc.indirect_reference_syntax, setting);
        assert_eq!(report.warnings.iter().any(|warning| warning.contains(URI)), syntax.is_some() && setting.is_none());
        assert!(!report.warnings.iter().any(|warning| warning.contains("GridCraft uses A1 for INDIRECT")));

        let saved = write_xlsx(&wb).unwrap();
        let (reopened, _) = read_xlsx(&saved).unwrap();
        assert_eq!(reopened.calc.r1c1, wb.calc.r1c1);
        assert_eq!(reopened.calc.indirect_reference_syntax, setting);
        for (cell, text) in
            [("B1", r#"INDIRECT("R1C1")"#), ("C1", r#"INDIRECT("R1C1",FALSE())"#), ("D1", r#"INDIRECT("A1",TRUE())"#), ("E1", r#"INDIRECT("A1")"#)]
        {
            let formula = reopened.sheet(0).unwrap().cell(CellRef::parse(cell).unwrap()).unwrap().formula.as_ref().unwrap();
            assert_eq!(formula.text, text);
        }
        for file in [saved, write_xlsx(&reopened).unwrap()] {
            let xml = part(&file, "xl/workbook.xml");
            if setting.is_some() {
                let syntax = syntax.unwrap();
                let expected =
                    format!(r#"<extLst><ext uri="{URI}" xmlns:loext="{LOEXT}"><loext:extCalcPr stringRefSyntax="{syntax}"/></ext></extLst>"#);
                assert_eq!(ext_lst(&xml), expected);
                let root = crate::xml::parse(xml.as_bytes()).unwrap();
                assert_eq!(root.child("calcPr").unwrap().attr("refMode"), Some(mode));
            } else {
                assert!(!xml.contains(URI) && !xml.contains("stringRefSyntax"), "{xml}");
            }
        }
    }
}

#[test]
fn a_new_workbook_has_no_ext_lists() {
    let saved = write_xlsx(&gridcraft_model::Workbook::new()).unwrap();
    assert!(!part(&saved, "xl/workbook.xml").contains("extLst"));
    assert!(!part(&saved, "xl/worksheets/sheet1.xml").contains("extLst"));
}
