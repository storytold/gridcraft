use gridcraft_formula::{FormulaLocale, parse, parse_input, print, print_input};

fn input(src: &str) -> String {
    print(&parse_input(src, FormulaLocale::It, |_| false).unwrap())
}

#[test]
fn italian_aliases_use_the_names_in_microsofts_italian_catalogue() {
    for (src, expected) in [
        ("=somma(A1:A10)", "SUM(A1:A10)"),
        ("MEDIA(A1:A10)", "AVERAGE(A1:A10)"),
        ("SE(A1>0;\"Sì\";\"No\")", "IF(A1>0,\"Sì\",\"No\")"),
        ("CONTA.NUMERI(A1:A10)", "COUNT(A1:A10)"),
        ("CONTA.VALORI(A1:A10)", "COUNTA(A1:A10)"),
        ("CONTA.SE(A1:A10;\">0\")", "COUNTIF(A1:A10,\">0\")"),
        ("SOMMA.SE(A1:A10;\">0\")", "SUMIF(A1:A10,\">0\")"),
        ("SOMMA.PIÙ.SE(A1:A10;B1:B10;\">0\")", "SUMIFS(A1:A10,B1:B10,\">0\")"),
        ("CERCA.VERT(A2;D:E;2;FALSO)", "VLOOKUP(A2,D:E,2,FALSE)"),
        ("CERCA.X(A2;D:D;E:E)", "XLOOKUP(A2,D:D,E:E)"),
        ("INDICE(A1:B5;2;1)", "INDEX(A1:B5,2,1)"),
        ("CONFRONTA(5;A1:A10;0)", "MATCH(5,A1:A10,0)"),
        ("DIVIDI.TESTO(A1;\",\")", "TEXTSPLIT(A1,\",\")"),
        ("COLLEG.IPERTESTUALE(\"https://example.test\")", "HYPERLINK(\"https://example.test\")"),
        ("SE.ERRORE(1/0;0)", "IFERROR(1/0,0)"),
        ("OGGI()", "TODAY()"),
        ("ADESSO()", "NOW()"),
        ("VAN(0,1;A1:A5)", "NPV(0.1,A1:A5)"),
        ("DATI.ORDINA(A1:B5;1)", "SORT(A1:B5,1)"),
        ("DATI.ORDINA.PER(A1:B5;B1:B5)", "SORTBY(A1:B5,B1:B5)"),
        ("TESTO.UNISCI(\",\";VERO;A1:A3)", "TEXTJOIN(\",\",TRUE,A1:A3)"),
    ] {
        assert_eq!(input(src), expected, "{src}");
    }
}

#[test]
fn italian_numbers_arrays_and_booleans_round_trip() {
    let it = FormulaLocale::It;
    let expr = parse_input("SE(VERO;SOMMA(1,5;2,25);0)", it, |_| false).unwrap();
    assert_eq!(print(&expr), "IF(TRUE,SUM(1.5,2.25),0)");
    assert_eq!(print_input(&expr, it, |_| false).unwrap(), "SE(VERO;SOMMA(1,5;2,25);0)");
    assert_eq!(input("SOMMA({1\\2;3\\4};5)"), "SUM({1,2;3,4},5)");
    assert_eq!(input("{VERO\\FALSO}"), "{TRUE,FALSE}");

    // Microsoft documents TRUE() and FALSE() as English function names; only literals are
    // localized to VERO/FALSO.
    assert_eq!(input("TRUE()+FALSE()"), "TRUE()+FALSE()");
    let expr = parse("IF(TRUE,SUM(1.5,2.25),FALSE)").unwrap();
    assert_eq!(print_input(&expr, it, |_| false).unwrap(), "SE(VERO;SOMMA(1,5;2,25);FALSO)");
}

#[test]
fn italian_errors_are_localized_but_table_specifiers_stay_as_documented() {
    for (it_error, en_error) in [
        ("#NULLO!", "#NULL!"),
        ("#DIV/0!", "#DIV/0!"),
        ("#VALORE!", "#VALUE!"),
        ("#RIF!", "#REF!"),
        ("#NOME?", "#NAME?"),
        ("#NUM!", "#NUM!"),
        ("#N/D", "#N/A"),
        ("#ESTRAZIONE_DATI_IN_CORSO", "#GETTING_DATA"),
    ] {
        let expr = parse_input(&format!("SE.ERRORE({it_error};0)"), FormulaLocale::It, |_| false).unwrap();
        assert_eq!(print(&expr), format!("IFERROR({en_error},0)"));
        assert_eq!(print_input(&expr, FormulaLocale::It, |_| false).unwrap(), format!("SE.ERRORE({it_error};0)"));
    }

    // Microsoft's Italian structured-reference documentation keeps the item tokens and commas
    // in English, even when the surrounding formula uses Italian separators.
    assert_eq!(input("SOMMA(Tabella1[[#Totals],[Importo]])"), "SUM(Tabella1[[#Totals],[Importo]])");
}

#[test]
fn english_names_remain_accepted_and_untranslated_names_remain_english() {
    assert_eq!(input("SUM(1;2)+MAX(3;4)+COS(0)"), "SUM(1,2)+MAX(3,4)+COS(0)");
    assert_eq!(FormulaLocale::It.canonical_name("SOMMA"), "SUM");
    assert_eq!(FormulaLocale::It.function_name("SUM"), "SOMMA");
    assert_eq!(FormulaLocale::It.function_name("TRUE"), "TRUE");
    assert_eq!(FormulaLocale::It.function_name("FALSE"), "FALSE");
    assert_eq!(print(&parse("SOMMA(1,2)+FALSO").unwrap()), "SOMMA(1,2)+FALSO");
}


#[test]
fn every_catalogued_italian_alias_round_trips() {
    for (english, italian) in FormulaLocale::It.aliases() {
        assert_eq!(FormulaLocale::It.canonical_name(italian), *english, "{italian}");
        assert_eq!(FormulaLocale::It.function_name(english), *italian, "{english}");
    }
}

#[test]
fn italian_defined_names_take_precedence_over_function_aliases() {
    let known = |name: &str| name.eq_ignore_ascii_case("SOMMA");
    let expr = parse_input("SOMMA(2;3)+SE(VERO;4;5)", FormulaLocale::It, known).unwrap();
    assert_eq!(print(&expr), "SOMMA(2,3)+IF(TRUE,4,5)");
}
