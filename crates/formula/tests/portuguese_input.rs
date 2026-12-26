use gridcraft_formula::{FormulaLocale, parse, parse_input, print, print_input};

fn input(src: &str) -> String {
    print(&parse_input(src, FormulaLocale::PtBr, |_| false).unwrap())
}

#[test]
fn portuguese_aliases_and_argument_separators() {
    for (src, expected) in [
        ("=soma(A1:A10)", "SUM(A1:A10)"),
        ("MÉDIA(A1:A10)", "AVERAGE(A1:A10)"),
        ("=se(A1>0;\"Sim\";\"Não\")", "IF(A1>0,\"Sim\",\"Não\")"),
        ("CONT.NÚM(A1:A10)", "COUNT(A1:A10)"),
        ("SOMASE(A1:A10;\">0\")", "SUMIF(A1:A10,\">0\")"),
        ("CONT.SE(A1:A10;\">0\")", "COUNTIF(A1:A10,\">0\")"),
        ("PROCV(A2;D:E;2;FALSO)", "VLOOKUP(A2,D:E,2,FALSE)"),
        ("PROCX(A2;D:D;E:E)", "XLOOKUP(A2,D:D,E:E)"),
        ("SEERRO(1/0;0)", "IFERROR(1/0,0)"),
        ("CONCATENAR(NÚM.CARACT(A1);ARRUMAR(B1))", "CONCATENATE(LEN(A1),TRIM(B1))"),
        ("HOJE()", "TODAY()"),
        ("=verdadeiro", "TRUE"),
        ("=falso", "FALSE"),
        ("=FALSO", "FALSE"),
        ("VERDADEIRO()", "TRUE()"),
        ("E(OU(VERDADEIRO;FALSO);NÃO(FALSO))", "AND(OR(TRUE,FALSE),NOT(FALSE))"),
        ("SOMA(1;SUM(2;3);MÉDIA(4;6))", "SUM(1,SUM(2,3),AVERAGE(4,6))"),
        ("LAMBDA(x;x+1)(2)", "LAMBDA(x,x+1)(2)"),
    ] {
        assert_eq!(input(src), expected, "{src}");
    }
}

#[test]
fn portuguese_decimal_comma_arrays_and_display() {
    let pt = FormulaLocale::PtBr;
    let expr = parse_input("SE(VERDADEIRO;SOMA(1,5;2,25);0)", pt, |_| false).unwrap();
    assert_eq!(print(&expr), "IF(TRUE,SUM(1.5,2.25),0)");
    assert_eq!(print_input(&expr, pt, |_| false).unwrap(), "SE(VERDADEIRO;SOMA(1,5;2,25);0)");
    assert_eq!(input("SOMA({1\\2;3\\4};5)"), "SUM({1,2;3,4},5)");
    assert_eq!(input("{VERDADEIRO\\FALSO}"), "{TRUE,FALSE}");
    let expr = parse(r#"IF(A1="a,b;c",VLOOKUP(0.25,D:E,2,FALSE),ROUND(A1,2))"#).unwrap();
    let shown = print_input(&expr, pt, |_| false).unwrap();
    assert_eq!(shown, r#"SE(A1="a,b;c";PROCV(0,25;D:E;2;FALSO);ARRED(A1;2))"#);
    assert_eq!(print(&parse_input(&shown, pt, |_| false).unwrap()), print(&expr));
}

#[test]
fn portuguese_input_preserves_defined_names_and_files_stay_english() {
    let known = |name: &str| name.eq_ignore_ascii_case("SOMA");
    let expr = parse_input("SOMA(2;3)+SE(VERDADEIRO;4;5)", FormulaLocale::PtBr, known).unwrap();
    assert_eq!(print(&expr), "SOMA(2,3)+IF(TRUE,4,5)");
    // File/API syntax ignores the Portuguese table.
    assert_eq!(print(&parse("SOMA(1,2)+FALSO").unwrap()), "SOMA(1,2)+FALSO");
    assert!(parse("{VERDADEIRO}").is_err());
    // Other languages do not pick up the Portuguese booleans.
    assert_eq!(print(&parse_input("=PRAWDA", FormulaLocale::Es, |_| false).unwrap()), "PRAWDA");
    assert_eq!(print(&parse_input("=VERDADEIRO", FormulaLocale::Pl, |_| false).unwrap()), "VERDADEIRO");
}

#[test]
fn portuguese_aliases_never_shadow_another_english_function() {
    for (en, local) in [("DATE", "DATA"), ("TEXT", "TEXTO"), ("RAND", "ALEATÓRIO")] {
        assert_eq!(FormulaLocale::PtBr.canonical_name(local), en);
        assert_eq!(FormulaLocale::PtBr.function_name(en), local);
    }
    // English names typed in Portuguese mode still work.
    assert_eq!(input("SUM(1;2)"), "SUM(1,2)");
}

#[test]
fn portuguese_names_beyond_the_common_functions() {
    for (src, expected) in [
        ("FILTRO(A1:B9;A1:A9>0)", "FILTER(A1:B9,A1:A9>0)"),
        ("CLASSIFICARPOR(A1:A9;B1:B9)", "SORTBY(A1:A9,B1:B9)"),
        ("DIVIDIRTEXTO(A1;\",\")", "TEXTSPLIT(A1,\",\")"),
        ("EMPILHARV(A1:A2;B1:B2)", "VSTACK(A1:A2,B1:B2)"),
        ("BDSOMA(A1:C9;\"Valor\";E1:E2)", "DSUM(A1:C9,\"Valor\",E1:E2)"),
        ("PREVISÃO.ETS(A1;B1:B9;C1:C9)", "FORECAST.ETS(A1,B1:B9,C1:C9)"),
        ("DISTNORMP(1)", "NORMSDIST(1)"),
        ("DATADIF(A1;B1;\"d\")", "DATEDIF(A1,B1,\"d\")"),
        ("PARÂMETRO(A1;1;\"a\";\"b\")", "SWITCH(A1,1,\"a\",\"b\")"),
        ("ÚNICO(A1:A9)", "UNIQUE(A1:A9)"),
        ("PEGAR(A1:B9;2)", "TAKE(A1:B9,2)"),
        ("DESCARTAR(A1:B9;1)", "DROP(A1:B9,1)"),
        ("EXPANDIR(A1:B2;3;3;0)", "EXPAND(A1:B2,3,3,0)"),
        ("PARACOL(A1:B2)", "TOCOL(A1:B2)"),
        ("PARALIN(A1:B2)", "TOROW(A1:B2)"),
        ("ESCOLHERLINS(A1:B9;1;3)", "CHOOSEROWS(A1:B9,1,3)"),
        ("ESCOLHERCOLS(A1:B9;2;1)", "CHOOSECOLS(A1:B9,2,1)"),
        ("QUEBRARLINS(A1:A9;3)", "WRAPROWS(A1:A9,3)"),
        ("QUEBRARCOLS(A1:A9;3)", "WRAPCOLS(A1:A9,3)"),
        ("INTERVALAR(A1:B9)", "TRIMRANGE(A1:B9)"),
        ("PORCENTAGEMDE(A1:A9;B1:B9)", "PERCENTOF(A1:A9,B1:B9)"),
        // Functions Brazilian Excel keeps in English.
        ("MAX(COS(1);MOD(5;2))", "MAX(COS(1),MOD(5,2))"),
        ("BYROW(A1:B2;LAMBDA(r;SOMA(r)))", "BYROW(A1:B2,LAMBDA(r,SUM(r)))"),
    ] {
        assert_eq!(input(src), expected, "{src}");
    }
}

#[test]
fn portuguese_excel_diaeresis_aliases_are_input_only() {
    for (src, expected, display) in [
        ("FREQÜÊNCIA(A1:A3;B1:B2)", "FREQUENCY(A1:A3,B1:B2)", "FREQUÊNCIA(A1:A3;B1:B2)"),
        ("SOMASEQÜÊNCIA(A1;0;2;B1:B4)", "SERIESSUM(A1,0,2,B1:B4)", "SOMASEQUÊNCIA(A1;0;2;B1:B4)"),
    ] {
        let expr = parse_input(src, FormulaLocale::PtBr, |_| false).unwrap();
        assert_eq!(print(&expr), expected, "{src}");
        assert_eq!(print_input(&expr, FormulaLocale::PtBr, |_| false).unwrap(), display, "{src}");
    }
}

#[test]
fn portuguese_error_values() {
    for (pt, en) in [
        ("#NULO!", "#NULL!"),
        ("#DIV/0!", "#DIV/0!"),
        ("#VALOR!", "#VALUE!"),
        ("#REF!", "#REF!"),
        ("#NOME?", "#NAME?"),
        ("#NÚM!", "#NUM!"),
        ("#N/D", "#N/A"),
        ("#OBTENDO_DADOS", "#GETTING_DATA"),
        ("#DESPEJAR!", "#SPILL!"),
        ("#CALC!", "#CALC!"),
    ] {
        let expr = parse_input(&format!("SEERRO({pt};0)"), FormulaLocale::PtBr, |_| false).unwrap();
        assert_eq!(print(&expr), format!("IFERROR({en},0)"));
        assert_eq!(print_input(&expr, FormulaLocale::PtBr, |_| false).unwrap(), format!("SEERRO({pt};0)"));
    }
    // Lower case and English spellings are accepted too.
    assert_eq!(input("=#n/d!"), "#N/A");
    assert_eq!(input("=#div/0!"), "#DIV/0!");
    assert_eq!(input("=#DIV/0!"), "#DIV/0!");
    // Other languages keep the English spellings.
    assert!(parse_input("=#VALOR!", FormulaLocale::Es, |_| false).is_err());
}

#[test]
fn portuguese_table_specifiers_and_separator() {
    for (pt, en) in [
        ("Tabela1[#Tudo]", "Tabela1[#All]"),
        ("Tabela1[#dados]", "Tabela1[#Data]"),
        ("Tabela1[[#Cabeçalhos];[Valor]]", "Tabela1[[#Headers],[Valor]]"),
        ("Tabela1[[#Totais];[Valor]:[Preço]]", "Tabela1[[#Totals],[Valor]:[Preço]]"),
        ("Tabela1[[#Esta Linha];[Valor]]", "Tabela1[@Valor]"),
        ("Tabela1[[Valor;netto]]", "Tabela1[Valor;netto]"),
    ] {
        assert_eq!(input(&format!("SOMA({pt})")), format!("SUM({en})"), "{pt}");
    }
    let expr = parse("SUM(Tabela1[[#Headers],[Valor]],Tabela1[#Data])").unwrap();
    assert_eq!(print_input(&expr, FormulaLocale::PtBr, |_| false).unwrap(), "SOMA(Tabela1[[#Cabeçalhos];[Valor]];Tabela1[#Dados])");
    // A column named with the separator round-trips.
    for src in ["SUM(Tabela1[Valor;netto])", "SUM(Tabela1[@Valor;netto])"] {
        let shown = print_input(&parse(src).unwrap(), FormulaLocale::PtBr, |_| false).unwrap();
        assert_eq!(input(&shown), src, "{shown}");
    }
}

#[test]
fn portuguese_bindings_match_non_ascii_case() {
    // `FALSO` refers to the LET name `falso`, not to the boolean.
    assert_eq!(input("LET(falso;7;FALSO+1)"), "LET(falso,7,FALSO+1)");
    assert_eq!(input("LAMBDA(já;JÁ*2)(3)"), "LAMBDA(já,JÁ*2)(3)");
    let expr = parse("LET(falso,7,FALSO+1)").unwrap();
    assert_eq!(print_input(&expr, FormulaLocale::PtBr, |_| false).unwrap(), "LET(falso;7;FALSO+1)");
}
