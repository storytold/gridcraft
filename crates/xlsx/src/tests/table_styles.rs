use gridcraft_core::{CellRef, Value};
use gridcraft_model::{BorderLine, BorderStyle, Color, Fill, PatternType};

use crate::{package::Package, read_xlsx, write_xlsx};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn table(id: u32, name: &str, range: &str, style: &str) -> String {
    format!(
        r#"<table xmlns="{MAIN}" id="{id}" name="{name}" displayName="{name}" ref="{range}">
        <autoFilter ref="{range}"/><tableColumns count="1"><tableColumn id="1" name="Amount"/></tableColumns>
        <tableStyleInfo name="{style}" showFirstColumn="0" showLastColumn="0" showRowStripes="1" showColumnStripes="0"/>
        </table>"#
    )
}

#[test]
fn named_table_style_and_its_formats_survive_an_xlsx_save() {
    for namespace in [MAIN, craft_xlsx::ns::MAIN_STRICT] {
        assert_table_style_roundtrip(namespace, None);
    }
}

#[test]
fn inline_table_dxf_number_format_overrides_the_global_entry() {
    for namespace in [MAIN, craft_xlsx::ns::MAIN_STRICT] {
        assert_table_style_roundtrip(namespace, Some("0.0%"));
    }
}

fn assert_table_style_roundtrip(input_main: &str, inline_code: Option<&str>) {
    let expected_code = inline_code.unwrap_or("0.000");
    let inline_format = inline_code.map_or_else(String::new, |code| format!(r#" formatCode="{code}""#));
    // Extend this generated fixture with bindings inherited from both DXF ancestors.
    let styles = format!(
        r#"<styleSheet xmlns="{input_main}" xmlns:s="{input_main}" xmlns:fx="urn:gridcraft:format-extension">
        <numFmts count="2"><numFmt numFmtId="177" formatCode="0.000"/><numFmt numFmtId="178" formatCode="0.00000"/></numFmts>
        <fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>
          <fill><patternFill patternType="solid"><fgColor rgb="FF445566"/></patternFill></fill></fills>
        <cellXfs count="3"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>
          <xf numFmtId="178" fontId="0" fillId="2" borderId="0" applyNumberFormat="1" applyFill="1"/>
          <xf numFmtId="177" fontId="0" fillId="0" borderId="0" applyNumberFormat="1"/></cellXfs>
        <dxfs count="3" xmlns:meta="urn:gridcraft:format-metadata">
          <dxf><fill><patternFill><bgColor rgb="FFAA2233"/></patternFill></fill></dxf>
          <dxf><fx:numFmt numFmtId="190" formatCode="extension-code"/><s:numFmt numFmtId="177"{inline_format}/><fill><core:gradientFill xmlns:core="{input_main}" degree="45">
            <stop position="0"><color rgb="FF111111"/></stop><stop position="1"><color rgb="FF222222"/></stop>
          </core:gradientFill></fill><extLst><ext uri="urn:gridcraft:format-extension"><fx:payload meta:hint="kept"/></ext></extLst></dxf>
          <dxf><fill><patternFill><bgColor rgb="FF239AC1"/></patternFill></fill></dxf>
        </dxfs>
        <tableStyles count="1" defaultTableStyle="HuntAccent" defaultPivotStyle="PivotStyleLight16">
          <tableStyle name="HuntAccent" table="1" pivot="0" count="5">
            <tableStyleElement type="wholeTable" dxfId="2"/>
            <tableStyleElement type="firstRowStripe" size="2" dxfId="1"/>
            <tableStyleElement type="secondRowStripe" size="3"/>
            <tableStyleElement type="firstColumn" dxfId="99"/>
            <tableStyleElement type="lastColumn" dxfId="bad"/>
          </tableStyle>
        </tableStyles></styleSheet>"#
    );
    let sheet_rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
        <Relationship Id="rId1" Type="{REL}/table" Target="../tables/table1.xml"/>
        <Relationship Id="rId2" Type="{REL}/table" Target="../tables/table2.xml"/></Relationships>"#
    );
    let custom = table(1, "CustomTable", "B1:B2", "HuntAccent");
    let builtin = table(2, "BuiltinTable", "D1:D2", "TableStyleMedium9");
    let input = super::minimal(
        r#"<sheetData>
          <row r="1"><c r="B1" t="inlineStr"><is><t>Amount</t></is></c><c r="D1" t="inlineStr"><is><t>Amount</t></is></c></row>
          <row r="2"><c r="B2"><v>17</v></c><c r="D2"><v>23</v></c><c r="F2" s="1"><v>11.5</v></c><c r="G2" s="2"><v>12.5</v></c></row>
        </sheetData>
        <conditionalFormatting sqref="F2"><cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>5</formula></cfRule></conditionalFormatting>
        <tableParts count="2"><tablePart r:id="rId1"/><tablePart r:id="rId2"/></tableParts>"#,
        &[
            ("xl/styles.xml", &styles),
            ("xl/worksheets/_rels/sheet1.xml.rels", &sheet_rels),
            ("xl/tables/table1.xml", &custom),
            ("xl/tables/table2.xml", &builtin),
        ],
        &format!(r#"<Relationship Id="rId2" Type="{REL}/styles" Target="styles.xml"/>"#),
        "",
    );

    let (book, _) = read_xlsx(&input).unwrap();
    let saved = write_xlsx(&book).unwrap();
    let (reopened, _) = read_xlsx(&saved).unwrap();
    let sheet = reopened.sheet(0).unwrap();
    assert_eq!(sheet.tables.iter().map(|table| table.style.as_str()).collect::<Vec<_>>(), ["HuntAccent", "TableStyleMedium9"]);
    assert_eq!(sheet.value(CellRef::new(1, 1)), Value::Number(17.0));
    assert_eq!(sheet.value(CellRef::new(1, 3)), Value::Number(23.0));
    let cell = sheet.cell(CellRef::new(1, 5)).unwrap();
    let cell_style = reopened.styles.get(cell.style);
    assert_eq!(cell_style.fill, Fill::solid(Color::Rgb(0x445566)));
    assert_eq!(cell_style.num_fmt.as_str(), "0.00000");
    let competing_cell = sheet.cell(CellRef::new(1, 6)).unwrap();
    assert_eq!(reopened.styles.get(competing_cell.style).num_fmt.as_str(), "0.000");

    let mut package = Package::open(&saved).unwrap();
    let sheet_xml = package.read_xml("xl/worksheets/sheet1.xml").unwrap().unwrap();
    let namespaces = craft_xml::Canonical::new(&[("", MAIN), ("fx", "urn:gridcraft:format-extension"), ("meta", "urn:gridcraft:format-metadata")]);
    let bytes = package.read("xl/styles.xml").unwrap().unwrap();
    let styles = craft_xml::Options::canonical(&namespaces).parse(&bytes).unwrap();
    let dxfs: Vec<_> = styles.child("dxfs").unwrap().children("dxf").collect();
    let collection = styles.child("tableStyles").unwrap();
    assert_eq!(collection.attr("defaultTableStyle"), Some("HuntAccent"));
    assert_eq!(collection.attr_u32("count"), Some(1));
    let style = collection.child("tableStyle").unwrap();
    assert_eq!(style.attr("name"), Some("HuntAccent"));
    assert_eq!((style.attr_bool("table"), style.attr_bool("pivot")), (Some(true), Some(false)));
    let element = |region| style.children("tableStyleElement").find(|element| element.attr("type") == Some(region));
    assert_eq!(style.attr_u32("count"), Some(3));
    let second_stripe = element("secondRowStripe").unwrap();
    assert_eq!(second_stripe.attr_u32("size"), Some(3));
    assert_eq!(second_stripe.attr("dxfId"), None);
    assert!(element("firstColumn").is_none());
    assert!(element("lastColumn").is_none());
    let dxf = |region| {
        let element = element(region).unwrap();
        (element, dxfs[element.attr_u32("dxfId").unwrap() as usize])
    };
    let (_, whole_table) = dxf("wholeTable");
    assert_eq!(whole_table.path(&["fill", "patternFill", "bgColor"]).unwrap().attr("rgb"), Some("FF239AC1"));

    let (stripe, stripe_format) = dxf("firstRowStripe");
    assert_eq!(stripe.attr_u32("size"), Some(2));
    let gradient = stripe_format.path(&["fill", "gradientFill"]).unwrap();
    let stops: Vec<_> = gradient.children("stop").map(|stop| stop.child("color").unwrap().attr("rgb").unwrap()).collect();
    assert_eq!(stops, ["FF111111", "FF222222"]);
    assert_eq!(gradient.attr("degree"), Some("45"));
    let num_fmt = stripe_format.child("numFmt").unwrap();
    let fmt_id = num_fmt.attr_u32("numFmtId").unwrap();
    let number_formats = styles.child("numFmts").unwrap();
    let global_fmt = number_formats.children("numFmt").find(|fmt| fmt.attr_u32("numFmtId") == Some(fmt_id)).unwrap();
    assert_eq!(num_fmt.attr("formatCode"), Some(expected_code));
    assert_eq!(global_fmt.attr("formatCode"), Some(expected_code));
    if inline_code.is_some() {
        let competing_fmt = number_formats.children("numFmt").find(|fmt| fmt.attr("formatCode") == Some("0.000")).unwrap();
        assert_ne!(competing_fmt.attr_u32("numFmtId"), Some(fmt_id));
    }
    let foreign = stripe_format.child("fx:numFmt").unwrap();
    assert_eq!((foreign.attr("numFmtId"), foreign.attr("formatCode")), (Some("190"), Some("extension-code")));
    let payload = stripe_format.path(&["extLst", "ext", "fx:payload"]).unwrap();
    assert_eq!(payload.attr("meta:hint"), Some("kept"));

    let kept = reopened.preserved_table_styles.as_ref().unwrap();
    let formatted_stripe = kept.styles[0].elements.iter().find(|element| element.kind == "firstRowStripe").unwrap();
    assert_eq!(kept.dxfs[formatted_stripe.dxf.unwrap()].1.as_ref().unwrap().as_str(), expected_code);
    let stripe = kept.styles[0].elements.iter().find(|element| element.kind == "secondRowStripe").unwrap();
    assert_eq!((stripe.size, stripe.dxf), (Some(3), None));

    let rule = sheet_xml.path(&["conditionalFormatting", "cfRule"]).unwrap();
    let cf_dxf = dxfs[rule.attr_u32("dxfId").unwrap() as usize];
    assert_eq!(cf_dxf.path(&["fill", "patternFill", "bgColor"]).unwrap().attr("rgb"), Some("FFAA2233"));
}

#[test]
fn automatic_cell_colours_stay_automatic_beside_an_indexed_table_style() {
    // The source lists two colours past the 64 palette entries, where the system colours are.
    let source_palette: Vec<u32> = (0..66).map(|i| 0x10_2030 + i).collect();
    let colors: String = source_palette.iter().map(|color| format!(r#"<rgbColor rgb="FF{color:06X}"/>"#)).collect();
    let styles = format!(
        r#"<styleSheet xmlns="{MAIN}">
        <fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>
          <fill><patternFill patternType="lightGrid"><fgColor auto="1"/><bgColor auto="1"/></patternFill></fill></fills>
        <borders count="2"><border/><border><left style="thin"><color auto="1"/></left></border></borders>
        <cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>
          <xf numFmtId="0" fontId="0" fillId="2" borderId="1" applyFill="1" applyBorder="1"/></cellXfs>
        <dxfs count="1"><dxf><fill><patternFill><bgColor indexed="63"/></patternFill></fill></dxf></dxfs>
        <tableStyles count="1"><tableStyle name="IndexedAccent" table="1" pivot="0" count="1">
          <tableStyleElement type="wholeTable" dxfId="0"/></tableStyle></tableStyles>
        <colors><indexedColors>{colors}</indexedColors></colors></styleSheet>"#
    );
    let input = super::minimal(
        r#"<sheetData><row r="1"><c r="B1" t="inlineStr"><is><t>Amount</t></is></c></row>
          <row r="2"><c r="B2"><v>17</v></c><c r="F2" s="1"><v>11.5</v></c></row></sheetData>
        <tableParts count="1"><tablePart r:id="rId1"/></tableParts>"#,
        &[
            ("xl/styles.xml", &styles),
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                &format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                    <Relationship Id="rId1" Type="{REL}/table" Target="../tables/table1.xml"/></Relationships>"#
                ),
            ),
            ("xl/tables/table1.xml", &table(1, "IndexedTable", "B1:B2", "IndexedAccent")),
        ],
        &format!(r#"<Relationship Id="rId2" Type="{REL}/styles" Target="styles.xml"/>"#),
        "",
    );

    let (book, _) = read_xlsx(&input).unwrap();
    let saved = write_xlsx(&book).unwrap();
    let (reopened, _) = read_xlsx(&saved).unwrap();
    for (stage, workbook) in [("opened", &book), ("reopened", &reopened)] {
        let sheet = workbook.sheet(0).unwrap();
        let style = workbook.styles.get(sheet.cell(CellRef::new(1, 5)).unwrap().style);
        assert_eq!(style.borders.left, BorderLine { style: BorderStyle::Thin, color: Color::Auto }, "{stage}");
        assert_eq!(style.fill, Fill { pattern: PatternType::LightGrid, fg: Color::Auto, bg: Color::Auto }, "{stage}");
        assert_eq!(sheet.tables[0].style, "IndexedAccent", "{stage}");
    }

    let bytes = Package::open(&saved).unwrap().read("xl/styles.xml").unwrap().unwrap();
    let styles = craft_xml::parse(&bytes).unwrap();
    let element = styles.path(&["tableStyles", "tableStyle", "tableStyleElement"]).unwrap();
    let dxf = styles.child("dxfs").unwrap().children("dxf").nth(element.attr_u32("dxfId").unwrap() as usize).unwrap();
    assert_eq!(dxf.path(&["fill", "patternFill", "bgColor"]).unwrap().attr("indexed"), Some("63"));
    assert_eq!(reopened.preserved_table_styles.as_ref().unwrap().indexed_colors, source_palette[..64]);
}

#[test]
fn locale_number_formats_without_a_code_keep_their_id_in_table_styles() {
    // (source numFmt attributes, saved id, saved code). Excel's East Asian builds resolve 27 and 58 themselves.
    let cases = [
        (r#"numFmtId="27""#, "27", None),
        (r#"numFmtId="58""#, "58", None),
        // Controls: a code in the file, for an ordinary and for a locale id, goes through the allocator.
        (r#"numFmtId="177""#, "164", Some("0.000")),
        (r#"numFmtId="30""#, "165", Some("yyyy/m/d")),
        (r#"numFmtId="57" formatCode="0.0000""#, "166", Some("0.0000")),
        (r#"numFmtId="10""#, "10", Some("0.00%")),
        // The bracket formats 37–40 follow the reader's locale too: a bare id and a code stay apart (#5894).
        (r#"numFmtId="39""#, "39", Some("#,##0.00;(#,##0.00)")),
        (r##"numFmtId="191" formatCode="#,##0.00;(#,##0.00)""##, "167", Some("#,##0.00;(#,##0.00)")),
        // So does an id of theirs that the file declares itself.
        (r#"numFmtId="38""#, "168", Some("#,##0 ;[Red](#,##0)")),
        (r#"numFmtId="31""#, "0", Some("General")),
        // Ids outside the locale ranges that nothing resolves still become General.
        (r#"numFmtId="26""#, "0", Some("General")),
        (r#"numFmtId="190""#, "0", Some("General")),
    ];
    let dxfs: String = cases.iter().map(|(attrs, ..)| format!("<dxf><numFmt {attrs}/></dxf>")).collect();
    let elements: String = (0..cases.len()).map(|i| format!(r#"<tableStyleElement type="wholeTable" dxfId="{i}"/>"#)).collect();
    let styles = format!(
        r##"<styleSheet xmlns="{MAIN}">
        <numFmts count="4"><numFmt numFmtId="177" formatCode="0.000"/><numFmt numFmtId="30" formatCode="yyyy/m/d"/>
        <numFmt numFmtId="31" formatCode="General"/><numFmt numFmtId="38" formatCode="#,##0 ;[Red](#,##0)"/></numFmts>
        <cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellXfs>
        <dxfs count="{0}">{dxfs}</dxfs>
        <tableStyles count="1"><tableStyle name="LocaleDates" count="{0}">{elements}</tableStyle></tableStyles></styleSheet>"##,
        cases.len()
    );
    let mut bytes = super::minimal(
        "<sheetData/>",
        &[("xl/styles.xml", &styles)],
        &format!(r#"<Relationship Id="rId2" Type="{REL}/styles" Target="styles.xml"/>"#),
        "",
    );

    // The second save starts from the file the first one wrote.
    for save in ["first save", "second save"] {
        bytes = write_xlsx(&read_xlsx(&bytes).unwrap().0).unwrap();
        let xml = Package::open(&bytes).unwrap().read("xl/styles.xml").unwrap().unwrap();
        let styles = craft_xml::parse(&xml).unwrap();
        let dxfs: Vec<_> = styles.child("dxfs").unwrap().children("dxf").collect();
        let elements: Vec<_> = styles.path(&["tableStyles", "tableStyle"]).unwrap().children("tableStyleElement").collect();
        assert_eq!(elements.len(), cases.len(), "{save}");
        for (element, (source, id, code)) in elements.iter().zip(cases) {
            let num_fmt = dxfs[element.attr_u32("dxfId").unwrap() as usize].child("numFmt").unwrap();
            assert_eq!((num_fmt.attr("numFmtId"), num_fmt.attr("formatCode")), (Some(id), code), "{save}: {source}");
        }
        let declared: Vec<_> =
            styles.child("numFmts").unwrap().children("numFmt").map(|f| (f.attr("numFmtId").unwrap(), f.attr("formatCode").unwrap())).collect();
        assert_eq!(
            declared,
            [("164", "0.000"), ("165", "yyyy/m/d"), ("166", "0.0000"), ("167", "#,##0.00;(#,##0.00)"), ("168", "#,##0 ;[Red](#,##0)")],
            "{save}"
        );
    }
}
