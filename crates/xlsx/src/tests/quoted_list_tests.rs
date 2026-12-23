//! Validation lists whose items need quotes, kept in `x12ac:list` with a plain fallback.

use gridcraft_model::Validation;

use super::minimal;
use crate::package::Package;
use crate::{read_xlsx, write_xlsx};

const MC: &str = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const X12AC: &str = "http://schemas.microsoft.com/office/spreadsheetml/2011/1/ac";

fn choice(list: &str) -> String {
    format!(r#"<mc:Choice xmlns:x12ac="{X12AC}" Requires="x12ac"><x12ac:list>{list}</x12ac:list></mc:Choice>"#)
}

fn fallback(formula: &str) -> String {
    format!("<mc:Fallback><formula1>{formula}</formula1></mc:Fallback>")
}

fn alternatives(branches: &str) -> String {
    format!("<mc:AlternateContent {MC}>{branches}</mc:AlternateContent>")
}

fn rule(kind: &str, cell: &str, body: &str) -> String {
    format!(
        r#"<dataValidation type="{kind}" allowBlank="1" showErrorMessage="1" promptTitle="P" prompt="pick" sqref="{cell}">{body}</dataValidation>"#
    )
}

fn book(rules: &[String]) -> Vec<u8> {
    let body = format!(r#"<sheetData/><dataValidations count="{}">{}</dataValidations>"#, rules.len(), rules.concat());
    minimal(&body, &[], "", "")
}

fn validations(bytes: &[u8]) -> Vec<Validation> {
    read_xlsx(bytes).unwrap().0.sheets[0].validations.clone()
}

fn save(bytes: &[u8]) -> Vec<u8> {
    write_xlsx(&read_xlsx(bytes).unwrap().0).unwrap()
}

fn sheet_xml(bytes: &[u8]) -> String {
    let mut pkg = Package::open(bytes).unwrap();
    String::from_utf8(pkg.read("xl/worksheets/sheet1.xml").unwrap().unwrap()).unwrap()
}

/// The source read for a rule, which must also survive two saves.
fn source(kind: &str, body: &str) -> String {
    let first = book(&[rule(kind, "C1", body)]);
    let read = validations(&first);
    let saved = save(&first);
    let again = save(&saved);
    assert_eq!(validations(&saved), read, "{body}");
    assert_eq!(sheet_xml(&again), sheet_xml(&saved), "{body}");
    read[0].f1.clone()
}

#[test]
fn a_list_in_alternatives_keeps_its_items() {
    let long = "x".repeat(300);
    let cases = [
        (choice(r#""RED,GREEN",BLUE"#) + &fallback(r#""RED,GREEN,BLUE""#), r#"""RED,GREEN",BLUE""#.to_string()),
        (choice(r#""RED,GREEN""#), r#"""RED,GREEN"""#.into()),
        (choice(r#"BLUE,"RED,GREEN""#), r#""BLUE,"RED,GREEN"""#.into()),
        (choice(r#""a ""b"", c",d"#), r#"""a ""b"", c",d""#.into()),
        (choice(r#"" lead",b"#), r#""" lead",b""#.into()),
        (choice("\n  \"a,b\",c\n"), r#"""a,b",c""#.into()),
        (choice("\"a &amp; b, &lt;c>\",é"), r#"""a & b, <c>",é""#.into()),
        (choice(&format!(r#""a,{long}",c"#)), format!(r#"""a,{long}",c""#)),
        // Items that a plain literal can hold are stored as one.
        (choice("a,b"), r#""a,b""#.into()),
        (choice(r#"say "hi",b"#), r#""say ""hi"",b""#.into()),
        (choice(r#"a,"",b"#), r#""a,,b""#.into()),
        // Without a usable choice the fallback is read.
        (fallback(r#""a,b""#), r#""a,b""#.into()),
        (fallback("$A$1:$A$3"), "=$A$1:$A$3".into()),
        (choice("") + &fallback("Other!$A$1:$A$3"), "=Other!$A$1:$A$3".into()),
        (choice(r#""a,b""#).replace(X12AC, "urn:later") + &fallback(r#""c,d""#), r#""c,d""#.into()),
        (choice(r#""a,b" ,c"#) + &fallback(r#""a,b,c""#), r#""a,b,c""#.into()),
        (choice(r#""a,b",c"#).replace(r#"Requires="x12ac""#, &format!(r#"xmlns:x14="{X14}" Requires="x14 x12ac""#)), r#"""a,b",c""#.into()),
        // A choice that also needs something unknown is not for this reader.
        (
            choice(r#""a,b",c"#).replace(r#"Requires="x12ac""#, r#"xmlns:later="urn:later" Requires="x12ac later""#) + &fallback(r#""c,d""#),
            r#""c,d""#.into(),
        ),
        (String::new(), String::new()),
    ];
    for (branches, expected) in cases {
        assert_eq!(source("list", &alternatives(&branches)), expected, "{branches}");
    }
}

#[test]
fn other_kinds_read_the_fallback_formulas() {
    let both = format!("{}<mc:Fallback><formula1>1</formula1><formula2>9</formula2></mc:Fallback>", choice(r#""a,b",c"#));
    let read = validations(&save(&book(&[rule("whole", "C1", &alternatives(&both))])));
    assert_eq!((read[0].f1.as_str(), read[0].f2.as_deref()), ("1", Some("9")));
    assert_eq!(source("custom", &alternatives(&(choice(r#""a,b",c"#) + &fallback("A1&gt;0")))), "A1>0");
}

#[test]
fn only_quoted_lists_are_saved_as_alternatives() {
    let plain = [
        rule("list", "A1", r#"<formula1>"a,b"</formula1>"#),
        rule("list", "A2", r#"<formula1>"say ""hi"",b"</formula1>"#),
        rule("list", "A3", r#"<formula1>""""</formula1>"#),
        rule("list", "A4", "<formula1>$F$1:$F$3</formula1>"),
        rule("list", "A7", r#"<formula1>"Yes", "No","Maybe", "N/A"</formula1>"#),
        rule("whole", "A5", "<formula1>1</formula1><formula2>9</formula2>"),
        rule("custom", "A6", r#"<formula1>A6&lt;&gt;"a,b"</formula1>"#),
    ];
    let quoted = rule("list", "C1", &alternatives(&(choice(r#""a,&amp;b",c"#) + &fallback(r#""a,&amp;b,c""#))));
    let without = sheet_xml(&save(&book(&plain)));
    assert!(!without.contains("AlternateContent"), "{without}");

    let mut rules = plain.to_vec();
    rules.insert(3, quoted.clone());
    let with = sheet_xml(&save(&book(&rules)));
    assert_eq!(with.matches(&quoted).count(), 1, "{with}");
    assert_eq!(with.replace(&quoted, "").replace(r#"count="8""#, r#"count="7""#), without);
}

#[test]
fn an_extension_rule_keeps_its_quoted_list() {
    let ext = format!(
        r#"<sheetData/><extLst><ext xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" uri="{{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}}"><x14:dataValidations xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main" count="2"><x14:dataValidation type="list">{}<xm:sqref>G1</xm:sqref></x14:dataValidation><x14:dataValidation type="list"><x14:formula1><xm:f>Other!$A$1:$A$3</xm:f></x14:formula1><xm:sqref>G2</xm:sqref></x14:dataValidation></x14:dataValidations></ext></extLst>"#,
        alternatives(&choice(r#""a,b",c"#))
    );
    let saved = save(&minimal(&ext, &[], "", ""));
    let sources: Vec<String> = validations(&saved).into_iter().map(|v| v.f1).collect();
    assert_eq!(sources, [r#"""a,b",c""#, "=Other!$A$1:$A$3"]);
}

#[test]
fn malformed_quotes_are_read_without_a_panic() {
    for list in ["\"", "\"\"", "\"\"\"", "\"a,b", "\"a\"b,c", ",", ",,\"", "\"a,b\",", "\"é\"é", "\"a,b\",\""] {
        source("list", &alternatives(&choice(list)));
    }
}
