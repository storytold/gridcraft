// Russian function-name aliases and `;`-separated argument lists at the formula-entry
// boundary; file syntax stays English. Names are Cyrillic (upper case in ru-RU Excel),
// so the comparisons here are case-folded beyond ASCII.
use gridcraft_formula::{FormulaLocale, RUSSIAN, parse, parse_input, print, print_input};

fn ru(src: &str) -> String {
    print(&parse_input(src, FormulaLocale::Ru, |_| false).unwrap())
}

#[test]
fn russian_aliases_and_argument_separators() {
    for (src, expected) in [
        ("=СУММ(A1:A10)", "SUM(A1:A10)"),
        ("СРЗНАЧ(A1:A10)", "AVERAGE(A1:A10)"),
        ("ЕСЛИ(A1>0;\"да\";\"нет\")", "IF(A1>0,\"да\",\"нет\")"),
        ("СЧЁТ(A1:A10)", "COUNT(A1:A10)"),
        ("СЧЁТЗ(A1:A10)", "COUNTA(A1:A10)"),
        ("СУММЕСЛИ(A1:A10;\">0\")", "SUMIF(A1:A10,\">0\")"),
        ("СЧЁТЕСЛИ(A1:A10;\">0\")", "COUNTIF(A1:A10,\">0\")"),
        ("ВПР(A2;D:E;2;ЛОЖЬ)", "VLOOKUP(A2,D:E,2,FALSE)"),
        ("ГПР(A2;D:E;2;ЛОЖЬ)", "HLOOKUP(A2,D:E,2,FALSE)"),
        ("ПРОСМОТРX(A2;B:B;C:C)", "XLOOKUP(A2,B:B,C:C)"),
        ("СЕГОДНЯ()", "TODAY()"),
        ("ЕСЛИОШИБКА(B2;0)", "IFERROR(B2,0)"),
        ("ПЛТ(0.08/12;10;10000)", "PMT(0.08/12,10,10000)"),
        ("=ИСТИНА", "TRUE"),
        ("=ложь", "FALSE"),
        ("СУММ(1;SUM(2;3);СРЗНАЧ(4;6))", "SUM(1,SUM(2,3),AVERAGE(4,6))"),
        ("SIN(PI())", "SIN(PI())"),
    ] {
        assert_eq!(ru(src), expected, "{src}");
    }
}

#[test]
fn russian_names_resolve_case_insensitively() {
    // Russian Excel shows names in upper case, but lower-case entry must parse the same way.
    assert_eq!(ru("сумм(a1)"), ru("СУММ(A1)"));
    assert_eq!(ru("Счёт(A1)"), "COUNT(A1)");
}

#[test]
fn russian_uses_dot_for_decimals_and_semicolon_for_lists() {
    let expr = parse_input("ЕСЛИ(ИСТИНА;СУММ(1.5;2.25);0)", FormulaLocale::Ru, |_| false).unwrap();
    assert_eq!(print(&expr), "IF(TRUE,SUM(1.5,2.25),0)");
    assert_eq!(print_input(&expr, FormulaLocale::Ru, |_| false).unwrap(), "ЕСЛИ(ИСТИНА;СУММ(1.5;2.25);0)");
    // A comma is not an argument separator in Russian entry, and a semicolon is not one in English.
    assert!(parse_input("СУММ(1,2)", FormulaLocale::Ru, |_| false).is_err());
    assert!(parse_input("SUM(1;2)", FormulaLocale::En, |_| false).is_err());
    // Arrays: `\\` separates columns, `;` rows.
    assert_eq!(ru("СУММ({1\\2;3\\4})"), "SUM({1,2;3,4})");
}

#[test]
fn russian_display_round_trips() {
    let expr = parse(r#"IF(A1="a,b;c",CONCAT("1.5",","),SUM(0.25,A1:A3))"#).unwrap();
    let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
    assert_eq!(shown, "ЕСЛИ(A1=\"a,b;c\";СЦЕП(\"1.5\";\",\");СУММ(0.25;A1:A3))");
    assert_eq!(print(&parse_input(&shown, FormulaLocale::Ru, |_| false).unwrap()), print(&expr));
}

#[test]
fn russian_input_keeps_defined_names_and_english_names_alone() {
    // A defined name called СУММ wins over the alias, exactly like the Spanish table.
    let known = |name: &str| name == "СУММ";
    let expr = parse_input("СУММ(2;3)+ЕСЛИ(ИСТИНА;1;2)", FormulaLocale::Ru, known).unwrap();
    assert_eq!(print(&expr), "СУММ(2,3)+IF(TRUE,1,2)");
    // Untranslated functions (Latin names in ru-RU Excel) keep working through the canonical spelling.
    assert_eq!(ru("SIN(0)+COS(0)+SUM(1;2)"), "SIN(0)+COS(0)+SUM(1,2)");
}

#[test]
fn russian_names_ignore_yo_vs_e() {
    // Russian Excel treats е and ё as the same letter: СЧЕТ is as valid as СЧЁТ (COUNT).
    let e = parse_input("СЧЕТ(A1:A2)", FormulaLocale::Ru, |_| false).unwrap();
    let with_yo = parse_input("СЧЁТ(A1:A2)", FormulaLocale::Ru, |_| false).unwrap();
    assert_eq!(e, with_yo);
    assert!(matches!(&e, gridcraft_formula::Expr::Call(name, _) if name == "COUNT"));
}

#[test]
fn russian_display_names_are_unique_per_function() {
    // A duplicated Russian alias would make one function display as another (TEXTJOIN shared
    // СЦЕПИТЬ with CONCATENATE and printed as it). The whole table, not a sample, must stay
    // one-to-one after the ё/е fold the parser applies on entry.
    let fold = |s: &str| -> String { s.chars().flat_map(char::to_uppercase).map(|c| if c == 'Ё' { 'Е' } else { c }).collect() };
    let mut owner: std::collections::HashMap<String, &str> = Default::default();
    for (en, ru) in RUSSIAN {
        if let Some(prev) = owner.insert(fold(ru), en) {
            panic!("Russian alias {ru} is shared by {prev} and {en}");
        }
    }
    // Display and canonical lookups agree for every entry, in both directions.
    for (en, ru) in RUSSIAN {
        assert_eq!(FormulaLocale::Ru.function_name(en), *ru);
        assert_eq!(FormulaLocale::Ru.canonical_name(ru), *en);
    }
    // The former collision stays resolved: CONCATENATE owns СЦЕПИТЬ; TEXTJOIN keeps its canonical
    // name (no ru-RU alias in this table; decision recorded on the review thread).
    assert_eq!(FormulaLocale::Ru.function_name("CONCATENATE"), "СЦЕПИТЬ");
    assert_eq!(FormulaLocale::Ru.canonical_name("СЦЕПИТЬ"), "CONCATENATE");
    assert_eq!(FormulaLocale::Ru.function_name("TEXTJOIN"), "TEXTJOIN");
    assert_eq!(FormulaLocale::Ru.canonical_name("TEXTJOIN"), "TEXTJOIN");
}

#[test]
fn russian_textjoin_round_trips_and_evaluates() {
    // The collision opened as "TEXTJOIN prints as СЦЕПИТЬ": pin the whole loop for the function —
    // Russian-style entry parses to the real TEXTJOIN, the evaluator computes it, and the
    // localized print does not borrow CONCATENATE's alias.
    use gridcraft_calc::evaluate;
    use gridcraft_core::{CellRef, Value};
    use gridcraft_model::{Cell, Formula, Workbook};
    let localized = "TEXTJOIN(\"-\";ИСТИНА;\"a\";\"б\";\"c\")";
    let expr = parse_input(localized, FormulaLocale::Ru, |_| false).unwrap();
    assert!(matches!(&expr, gridcraft_formula::Expr::Call(name, _) if name == "TEXTJOIN"));
    let canonical = print(&expr);
    assert_eq!(FormulaLocale::Ru.function_name("TEXTJOIN"), "TEXTJOIN");
    let mut wb = Workbook::new();
    let at = CellRef::parse("A1").unwrap();
    wb.sheet_mut(0).unwrap().cells.set(at, Cell::formula(Formula::new(&canonical)));
    assert_eq!(evaluate(&wb, 0, at, &canonical), Value::Text("a-б-c".into()));
}
