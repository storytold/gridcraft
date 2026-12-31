use gridcraft_formula::{FormulaLocale, parse, parse_input, print, print_input};

const SEMICOLON: FormulaLocale = FormulaLocale::Semicolon;

fn read(src: &str) -> String {
    print(&parse_input(src, SEMICOLON, |_| false).unwrap())
}

#[test]
fn arguments_are_separated_by_semicolons_and_decimals_are_commas() {
    for (src, canonical) in [
        ("=MAX(4;8)", "MAX(4,8)"),
        ("POWER(1,5;3)", "POWER(1.5,3)"),
        ("IF(B2<0,25;MIN(2;3);\"none\")", "IF(B2<0.25,MIN(2,3),\"none\")"),
        ("AVERAGE(1;AVERAGE(2;4);ABS(-6))", "AVERAGE(1,AVERAGE(2,4),ABS(-6))"),
        ("SUM({0,5\\1,25;2\\4})", "SUM({0.5,1.25;2,4})"),
        ("COUNT((A1:A2;B1:B2))", "COUNT((A1:A2,B1:B2))"),
        ("=C3*1,2*0,8", "C3*1.2*0.8"),
    ] {
        assert_eq!(read(src), canonical, "{src}");
    }
}

#[test]
fn function_names_and_booleans_stay_english() {
    assert_eq!(read("IF(FALSE;5;6)"), "IF(FALSE,5,6)");
    assert_eq!(read("AND(FALSE;TRUE)"), "AND(FALSE,TRUE)");
    // A name this syntax does not know is not renamed to something it does.
    assert_eq!(read("TOTALE(1;2)"), "TOTALE(1,2)");
}

#[test]
fn an_english_argument_separator_between_references_is_refused() {
    assert!(parse_input("SUM(A1,B1)", SEMICOLON, |_| false).is_err());
    // Between numbers the comma reads as a decimal, so this is one argument, not two.
    assert_eq!(read("SUM(3,5)"), "SUM(3.5)");
}

#[test]
fn what_is_shown_reads_back_as_the_same_formula() {
    let canonical = "IF(A1>0.75,MIN(1.5,2),SUM({1,2;3,4}))";
    let expr = parse(canonical).unwrap();
    let shown = print_input(&expr, SEMICOLON, |_| false).unwrap();
    assert_ne!(shown, canonical);
    assert!(shown.contains(';') && shown.contains("0,75"), "{shown}");
    assert_eq!(read(&shown), canonical);
    // Names and booleans are not translated on the way out either.
    let expr = parse("IF(TRUE,MAX(1),FALSE)").unwrap();
    assert_eq!(print_input(&expr, SEMICOLON, |_| false).unwrap(), "IF(TRUE;MAX(1);FALSE)");
}

#[test]
fn the_other_syntaxes_keep_their_separators() {
    assert_eq!(print(&parse_input("SUM(1.5,2)", FormulaLocale::En, |_| false).unwrap()), "SUM(1.5,2)");
    assert!(parse_input("SUM(1;2)", FormulaLocale::En, |_| false).is_err());
    assert_eq!(print(&parse_input("SUMA(1,5;2)", FormulaLocale::Es, |_| false).unwrap()), "SUM(1.5,2)");
    assert_eq!(FormulaLocale::default(), FormulaLocale::En);
}
