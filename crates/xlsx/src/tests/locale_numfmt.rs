//! Number formats whose meaning depends on the reader's locale are written with their code: the
//! currency formats 5–8 and the accounting formats with a currency, 42 and 44. Written as a bare
//! built-in id, LibreOffice and Excel in other locales show their own version (a 44 cell holding
//! -0.14 reads `$ (0.14)` in US Excel but `- 0.14` in LibreOffice). The bracket formats 37–40 also
//! depend on the locale, so a file's own code stays a code and a bare 37–40 stays that id.

use std::io::Read;
use std::sync::Arc;

use gridcraft_core::{CellRef, Value};
use gridcraft_model::*;

use crate::tables::builtin_format;
use crate::xml::{self, El};
use crate::{read_xlsx, write_xlsx};

fn styles_xml(bytes: &[u8]) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    zip.by_name("xl/styles.xml").unwrap().read_to_string(&mut s).unwrap();
    s
}

/// Writes one cell formatted with `code`; returns the `numFmtId` its cell format points at, the
/// `styles.xml` and the code read back.
fn round_trip(code: &str) -> (u32, String, String) {
    let mut wb = Workbook::new();
    let style = wb.styles.derive(StyleId::DEFAULT, |s| s.num_fmt = NumFmt::new(code));
    let mut sheet = Sheet::new("Sheet1");
    sheet.cells.set(CellRef::new(0, 0), Cell { value: Value::Number(-0.14), formula: None, style, py: None });
    wb.sheets = vec![Arc::new(sheet)];
    let bytes = write_xlsx(&wb).unwrap();
    let xml = styles_xml(&bytes);
    let xfs = &xml[xml.find("<cellXfs").unwrap()..];
    let id = xfs
        .match_indices("numFmtId=\"")
        .map(|(i, m)| xfs[i + m.len()..].split('"').next().unwrap().parse::<u32>().unwrap())
        .find(|&id| id != 0)
        .unwrap();
    let (back, _) = read_xlsx(&bytes).unwrap();
    let st = back.styles.get(back.sheet(0).unwrap().cell(CellRef::new(0, 0)).unwrap().style);
    (id, xml, st.num_fmt.as_str().to_string())
}

#[test]
fn currency_and_accounting_formats_are_written_with_their_code() {
    for builtin in [5, 6, 7, 8, 42, 44] {
        let code = builtin_format(builtin).unwrap();
        let (id, xml, back) = round_trip(code);
        assert!(id >= 164, "format {builtin} written as built-in id {id}");
        assert!(xml.contains(&format!("<numFmt numFmtId=\"{id}\"")), "format {builtin}: no <numFmt> for id {id}");
        assert_eq!(back, code, "format {builtin}");
    }
}

#[test]
fn locale_independent_built_ins_keep_their_id() {
    for builtin in [3, 4, 10, 14, 41, 43, 49] {
        let (id, _, back) = round_trip(builtin_format(builtin).unwrap());
        assert_eq!(id, builtin);
        assert_eq!(back, builtin_format(builtin).unwrap());
    }
}

/// #5894: one workbook states each bracket format both ways, in cells, named styles and the
/// differential formats of conditional formatting rules.
#[test]
fn bracket_formats_keep_the_built_in_id_or_the_custom_code_the_file_states() {
    let builtins = [37, 38, 39, 40];
    let code = |id: u32| builtin_format(id).unwrap();
    // Source format ids: 37–40 on their own, then the same codes as custom formats 170–173.
    let source: Vec<u32> = builtins.into_iter().chain(170..174).collect();
    let each = |f: &dyn Fn(usize, u32) -> String| -> String { source.iter().enumerate().map(|(i, &id)| f(i, id)).collect() };
    let xfs = each(&|_, id| format!(r#"<xf numFmtId="{id}" applyNumberFormat="1"/>"#));
    let styles = format!(
        r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="4">{}</numFmts>
        <cellStyleXfs count="9"><xf numFmtId="0"/>{xfs}</cellStyleXfs><cellXfs count="9"><xf numFmtId="0"/>{xfs}</cellXfs>
        <cellStyles count="8">{}</cellStyles><dxfs count="8">{}</dxfs></styleSheet>"#,
        builtins.map(|id| format!(r#"<numFmt numFmtId="{}" formatCode="{}"/>"#, id + 133, code(id))).concat(),
        each(&|i, _| format!(r#"<cellStyle name="Loss {i}" xfId="{}"/>"#, i + 1)),
        each(&|i, id| format!(r#"<dxf><numFmt numFmtId="{id}" formatCode="{}"/></dxf>"#, code(builtins[i % 4]))),
    );
    let body = format!(
        "<sheetData>{}</sheetData>{}",
        each(&|i, _| format!(r#"<row r="{0}"><c r="A{0}" s="{0}"><v>-5</v></c></row>"#, i + 1)),
        each(&|i, _| format!(
            r#"<conditionalFormatting sqref="A{0}"><cfRule type="cellIs" operator="lessThan" dxfId="{i}" priority="{0}"><formula>0</formula></cfRule></conditionalFormatting>"#,
            i + 1
        )),
    );
    let rel = r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#;
    let mut bytes = super::minimal(&body, &[("xl/styles.xml", &styles)], rel, "");

    // The second save starts from the file the first one wrote.
    for save in ["first save", "second save"] {
        bytes = write_xlsx(&read_xlsx(&bytes).unwrap().0).unwrap();
        let part = |name: &str| xml::parse(&crate::package::Package::open(&bytes).unwrap().read(name).unwrap().unwrap()).unwrap();
        let (styles, sheet) = (part("xl/styles.xml"), part("xl/worksheets/sheet1.xml"));
        let nth = |list: &str, i: u32| styles.child(list).unwrap().children.get(i as usize).unwrap();
        let declared = |id: u32| {
            let format = styles.child("numFmts").and_then(|list| list.kids("numFmt").find(|f| f.attr_u32("numFmtId") == Some(id)));
            format.map(|f| f.attr("formatCode").unwrap().to_string())
        };
        let check = |i: usize, format: &El, place: &str| {
            let id = format.attr_u32("numFmtId").unwrap();
            let expected = code(builtins[i % 4]);
            if i < 4 {
                assert_eq!(id, builtins[i], "{save}, {place}: {expected}");
            } else {
                assert_eq!(declared(id).as_deref(), Some(expected), "{save}, {place}: written as {id}");
            }
        };
        let rules: Vec<&El> = sheet.kids("conditionalFormatting").collect();
        assert_eq!(sheet.child("sheetData").unwrap().children.len(), source.len());
        for (i, row) in sheet.child("sheetData").unwrap().kids("row").enumerate() {
            check(i, nth("cellXfs", row.child("c").unwrap().attr_u32("s").unwrap()), "cell");
            let name = format!("Loss {i}");
            let named = styles.child("cellStyles").unwrap().kids("cellStyle").find(|c| c.attr("name") == Some(&name)).unwrap();
            check(i, nth("cellStyleXfs", named.attr_u32("xfId").unwrap()), "named style");
            let at = format!("A{}", i + 1);
            let rule = rules.iter().find(|r| r.attr("sqref") == Some(&at)).unwrap().child("cfRule").unwrap();
            check(i, nth("dxfs", rule.attr_u32("dxfId").unwrap()).child("numFmt").unwrap(), "conditional format");
        }
    }
}

/// #5894: a rule's format whose id the file declares itself is a custom format, also when no cell
/// uses the id and the rule repeats the code.
#[test]
fn a_rule_format_with_an_id_the_file_declares_stays_custom() {
    let code = builtin_format(38).unwrap();
    let dxf = format!(r#"<dxf><numFmt numFmtId="38" formatCode="{code}"/></dxf>"#);
    let styles = format!(
        r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="1"><numFmt numFmtId="38" formatCode="{code}"/></numFmts>
        <cellXfs count="1"><xf numFmtId="0"/></cellXfs><dxfs count="1">{dxf}</dxfs></styleSheet>"#
    );
    let body = r#"<sheetData/><conditionalFormatting sqref="A1"><cfRule type="cellIs" operator="lessThan" dxfId="0" priority="1"><formula>0</formula></cfRule></conditionalFormatting>"#;
    let rel = r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#;
    let saved = write_xlsx(&read_xlsx(&super::minimal(body, &[("xl/styles.xml", &styles)], rel, "")).unwrap().0).unwrap();
    let styles = xml::parse(&crate::package::Package::open(&saved).unwrap().read("xl/styles.xml").unwrap().unwrap()).unwrap();
    let id = styles.child("dxfs").unwrap().children[0].child("numFmt").unwrap().attr_u32("numFmtId");
    let declared = styles.child("numFmts").and_then(|list| list.kids("numFmt").find(|f| f.attr_u32("numFmtId") == id));
    assert_eq!(declared.and_then(|f| f.attr("formatCode")), Some(code), "written as {id:?}");

    // The Excel 2010 rules state their format in the rule itself.
    let dxf = xml::parse(dxf.as_bytes()).unwrap();
    let kept = |declared| crate::styles::read_x14_dxf(&dxf, &[], &declared).num_fmt.xlsx_builtin_id();
    assert_eq!(kept(std::collections::HashMap::from([(38, code.to_string())])), None);
    assert_eq!(kept(std::collections::HashMap::new()), Some(38));
}
