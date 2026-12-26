use gridcraft_formula::{FormulaLocale, parse, parse_input, print, print_input};
use std::collections::HashSet;

fn canonical(src: &str) -> String {
    print(&parse_input(src, FormulaLocale::De, |_| false).unwrap())
}

#[test]
fn parses_and_prints_german_formulas() {
    assert_eq!(canonical("=SUMME(A1:A10;1,5)"), "SUM(A1:A10,1.5)");
    assert_eq!(canonical("=WENN(SVERWEIS(A1;B:C;2;FALSCH)>1,5;WAHR;FALSCH)"), "IF(VLOOKUP(A1,B:C,2,FALSE)>1.5,TRUE,FALSE)");
    assert_eq!(canonical("=WENNFEHLER(XVERWEIS(A1;B:B;C:C);0)"), "IFERROR(XLOOKUP(A1,B:B,C:C),0)");
    assert_eq!(canonical("=WENN(WAHR();MATRIXZUTEXT(A1:B2);FALSCH())"), "IF(TRUE(),ARRAYTOTEXT(A1:B2),FALSE())");
    assert_eq!(canonical("=MDURATION(A1;A2;0,05;0,04;2)"), "MDURATION(A1,A2,0.05,0.04,2)");

    let expr = parse("IF(VLOOKUP(A1,B:C,2,FALSE)>1.5,TRUE,FALSE)").unwrap();
    assert_eq!(print_input(&expr, FormulaLocale::De, |_| false).unwrap(), "WENN(SVERWEIS(A1;B:C;2;FALSCH)>1,5;WAHR;FALSCH)");
    let expr2 = parse("IF(TRUE(),ARRAYTOTEXT(A1:B2),FALSE())").unwrap();
    assert_eq!(print_input(&expr2, FormulaLocale::De, |_| false).unwrap(), "WENN(WAHR();MATRIXZUTEXT(A1:B2);FALSCH())");
}

#[test]
fn german_aliases_are_unique_and_round_trip() {
    let aliases = FormulaLocale::De.aliases();
    let mut seen_en = HashSet::new();
    let mut seen_de = HashSet::new();
    for &(en, de) in aliases {
        assert!(seen_en.insert(en.to_uppercase()), "duplicate English key: {en}");
        assert!(seen_de.insert(de.to_uppercase()), "duplicate German alias: {de}");
        assert_eq!(FormulaLocale::De.canonical_name(de), en);
        assert_eq!(FormulaLocale::De.function_name(en), de);
    }

    // No German alias may equal a *different* function's canonical English name.
    for &(en, de) in aliases {
        if !de.eq_ignore_ascii_case(en) {
            assert!(!seen_en.contains(&de.to_uppercase()), "German alias {de} (for {en}) collides with a canonical English name");
        }
    }
}

#[test]
fn german_errors_and_table_items_round_trip() {
    let expr = parse_input("SUMME(Tabelle1[[#Kopfzeilen];[Betrag]];Tabelle1[#Daten])", FormulaLocale::De, |_| false).unwrap();
    assert_eq!(print(&expr), "SUM(Tabelle1[[#Headers],[Betrag]],Tabelle1[#Data])");
    assert_eq!(print_input(&expr, FormulaLocale::De, |_| false).unwrap(), "SUMME(Tabelle1[[#Kopfzeilen];[Betrag]];Tabelle1[#Daten])");

    let err_expr = parse_input("WENNFEHLER(#BEZUG!;\"Fehler\")", FormulaLocale::De, |_| false).unwrap();
    assert_eq!(print(&err_expr), "IFERROR(#REF!,\"Fehler\")");
    assert_eq!(print_input(&err_expr, FormulaLocale::De, |_| false).unwrap(), "WENNFEHLER(#BEZUG!;\"Fehler\")");
}

#[test]
fn german_array_constants_separate_columns_with_a_dot() {
    assert_eq!(canonical("=SUMME({1.2.3})"), "SUM({1,2,3})");
    assert_eq!(canonical("=SUMME({1,5.2;-3.4})"), "SUM({1.5,2;-3,4})");
    assert_eq!(canonical("={\"a\".\"b\";WAHR.FALSCH;#NV.#WERT!}"), "{\"a\",\"b\";TRUE,FALSE;#N/A,#VALUE!}");
    let expr = parse("SUM({1.5,2;3,4})").unwrap();
    assert_eq!(print_input(&expr, FormulaLocale::De, |_| false).unwrap(), "SUMME({1,5.2;3.4})");
}
