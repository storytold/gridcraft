use gridcraft_formula::{FormulaLocale, parse, parse_input, print, print_input};

fn input(src: &str) -> String {
    print(&parse_input(src, FormulaLocale::Fr, |_| false).unwrap())
}

#[test]
fn french_aliases_and_argument_separators() {
    for (src, expected) in [
        ("=somme(A1:A10)", "SUM(A1:A10)"),
        ("MOYENNE(A1:A10)", "AVERAGE(A1:A10)"),
        ("=si(A1>0;\"Oui\";\"Non\")", "IF(A1>0,\"Oui\",\"Non\")"),
        ("NB(A1:A10)", "COUNT(A1:A10)"),
        ("SOMME.SI(A1:A10;\">0\")", "SUMIF(A1:A10,\">0\")"),
        ("NB.SI(A1:A10;\">0\")", "COUNTIF(A1:A10,\">0\")"),
        ("RECHERCHEV(A2;D:E;2;FAUX)", "VLOOKUP(A2,D:E,2,FALSE)"),
        ("RECHERCHEX(A2;D:D;E:E)", "XLOOKUP(A2,D:D,E:E)"),
        ("SIERREUR(1/0;0)", "IFERROR(1/0,0)"),
        ("CONCATENER(NBCAR(A1);SUPPRESPACE(B1))", "CONCATENATE(LEN(A1),TRIM(B1))"),
        ("AUJOURDHUI()", "TODAY()"),
        ("=vrai", "TRUE"),
        ("=faux", "FALSE"),
        ("=FAUX", "FALSE"),
        ("VRAI()", "TRUE()"),
        ("ET(OU(VRAI;FAUX);NON(FAUX))", "AND(OR(TRUE,FALSE),NOT(FALSE))"),
        ("SOMME(1;SUM(2;3);MOYENNE(4;6))", "SUM(1,SUM(2,3),AVERAGE(4,6))"),
        ("LAMBDA(x;x+1)(2)", "LAMBDA(x,x+1)(2)"),
    ] {
        assert_eq!(input(src), expected, "{src}");
    }
}

#[test]
fn french_decimal_comma_arrays_and_display() {
    let fr = FormulaLocale::Fr;
    let expr = parse_input("SI(VRAI;SOMME(1,5;2,25);0)", fr, |_| false).unwrap();
    assert_eq!(print(&expr), "IF(TRUE,SUM(1.5,2.25),0)");
    assert_eq!(print_input(&expr, fr, |_| false).unwrap(), "SI(VRAI;SOMME(1,5;2,25);0)");
    assert_eq!(input("SOMME({1\\2;3\\4};5)"), "SUM({1,2;3,4},5)");
    assert_eq!(input("{VRAI\\FAUX}"), "{TRUE,FALSE}");
    let expr = parse(r#"IF(A1="a,b;c",VLOOKUP(0.25,D:E,2,FALSE),ROUND(A1,2))"#).unwrap();
    let shown = print_input(&expr, fr, |_| false).unwrap();
    assert_eq!(shown, r#"SI(A1="a,b;c";RECHERCHEV(0,25;D:E;2;FAUX);ARRONDI(A1;2))"#);
    assert_eq!(print(&parse_input(&shown, fr, |_| false).unwrap()), print(&expr));
}

#[test]
fn french_input_preserves_defined_names_and_files_stay_english() {
    let known = |name: &str| name.eq_ignore_ascii_case("SOMME");
    let expr = parse_input("SOMME(2;3)+SI(VRAI;4;5)", FormulaLocale::Fr, known).unwrap();
    assert_eq!(print(&expr), "SOMME(2,3)+IF(TRUE,4,5)");
    // File/API syntax ignores the French table.
    assert_eq!(print(&parse("SOMME(1,2)+FAUX").unwrap()), "SOMME(1,2)+FAUX");
    assert!(parse("{VRAI}").is_err());
    // Spanish keeps its own booleans.
    assert_eq!(print(&parse_input("=VRAI", FormulaLocale::Es, |_| false).unwrap()), "VRAI");
}

#[test]
fn french_aliases_never_shadow_another_english_function() {
    for (en, local) in [("TEXT", "TEXTE"), ("RAND", "ALEA"), ("SUM", "SOMME")] {
        assert_eq!(FormulaLocale::Fr.canonical_name(local), en);
        assert_eq!(FormulaLocale::Fr.function_name(en), local);
    }
    // English names typed in French mode still work.
    assert_eq!(input("SUM(1;2)"), "SUM(1,2)");
    // `MIRR`'s French spelling is `TRIM`, which is the English text function, so it is not an alias.
    assert_eq!(FormulaLocale::Fr.canonical_name("TRIM"), "TRIM");
    assert_eq!(FormulaLocale::Fr.function_name("MIRR"), "MIRR");
}

#[test]
fn french_names_beyond_the_common_functions() {
    for (src, expected) in [
        ("FILTRE(A1:B9;A1:A9>0)", "FILTER(A1:B9,A1:A9>0)"),
        ("TRIERPAR(A1:A9;B1:B9)", "SORTBY(A1:A9,B1:B9)"),
        ("FRACTIONNER.TEXTE(A1;\",\")", "TEXTSPLIT(A1,\",\")"),
        ("ASSEMB.V(A1:A2;B1:B2)", "VSTACK(A1:A2,B1:B2)"),
        ("BDSOMME(A1:C9;\"Montant\";E1:E2)", "DSUM(A1:C9,\"Montant\",E1:E2)"),
        ("GROUPER.PAR(A1:A3;B1:B3;MOYENNE)", "GROUPBY(A1:A3,B1:B3,AVERAGE)"),
        ("PIVOTER.PAR(A1:A3;B1:B3;C1:C3;SOMME)", "PIVOTBY(A1:A3,B1:B3,C1:C3,SUM)"),
        ("POURCENTAGE.DE(A1;B1)", "PERCENTOF(A1,B1)"),
        ("MAX.SI.ENS(A1:A9;B1:B9;\">0\")", "MAXIFS(A1:A9,B1:B9,\">0\")"),
        ("MIN.SI.ENS(A1:A9;B1:B9;\">0\")", "MINIFS(A1:A9,B1:B9,\">0\")"),
        ("SI.MULTIPLE(A1;1;\"a\";\"b\")", "SWITCH(A1,1,\"a\",\"b\")"),
        // Functions French Excel keeps in English.
        ("MAX(COS(1);MOD(5;2))", "MAX(COS(1),MOD(5,2))"),
        ("UNIQUE(A1:A9)", "UNIQUE(A1:A9)"),
    ] {
        assert_eq!(input(src), expected, "{src}");
    }
}

#[test]
fn french_error_values() {
    for (fr, en) in [
        ("#NUL!", "#NULL!"),
        ("#VALEUR!", "#VALUE!"),
        ("#NOM?", "#NAME?"),
        ("#NOMBRE!", "#NUM!"),
        ("#PROPAGATION!", "#SPILL!"),
        // Same spelling as English.
        ("#DIV/0!", "#DIV/0!"),
        ("#REF!", "#REF!"),
        ("#N/A", "#N/A"),
        ("#CALC!", "#CALC!"),
        ("#GETTING_DATA", "#GETTING_DATA"),
    ] {
        let expr = parse_input(&format!("SIERREUR({fr};0)"), FormulaLocale::Fr, |_| false).unwrap();
        assert_eq!(print(&expr), format!("IFERROR({en},0)"));
        assert_eq!(print_input(&expr, FormulaLocale::Fr, |_| false).unwrap(), format!("SIERREUR({fr};0)"));
    }
    assert_eq!(input("=#valeur!"), "#VALUE!");
    assert_eq!(input("=#propagation!"), "#SPILL!");
    assert_eq!(input("=#epars!"), "#SPILL!");
    assert_eq!(input("=#VALUE!"), "#VALUE!");
    // The previous spill spelling is accepted, and shown as the current one.
    let old = parse_input("SIERREUR(#EPARS!;0)", FormulaLocale::Fr, |_| false).unwrap();
    assert_eq!(print(&old), "IFERROR(#SPILL!,0)");
    assert_eq!(print_input(&old, FormulaLocale::Fr, |_| false).unwrap(), "SIERREUR(#PROPAGATION!;0)");
    // Other languages keep the English spellings.
    assert!(parse_input("=#VALEUR!", FormulaLocale::Es, |_| false).is_err());
}

#[test]
fn french_table_specifiers_and_separator() {
    for (fr, en) in [
        ("Tableau1[#Tout]", "Tableau1[#All]"),
        ("Tableau1[#données]", "Tableau1[#Data]"),
        ("Tableau1[[#En-têtes];[Montant]]", "Tableau1[[#Headers],[Montant]]"),
        ("Tableau1[[#en-têtes];[Montant]]", "Tableau1[[#Headers],[Montant]]"),
        ("Tableau1[[#Totaux];[Montant]:[Prix]]", "Tableau1[[#Totals],[Montant]:[Prix]]"),
        ("Tableau1[[#Cette ligne];[Montant]]", "Tableau1[@Montant]"),
        ("Tableau1[[Montant;net]]", "Tableau1[Montant;net]"),
    ] {
        assert_eq!(input(&format!("SOMME({fr})")), format!("SUM({en})"), "{fr}");
    }
    let expr = parse("SUM(Tableau1[[#Headers],[Montant]],Tableau1[#Data])").unwrap();
    assert_eq!(print_input(&expr, FormulaLocale::Fr, |_| false).unwrap(), "SOMME(Tableau1[[#En-têtes];[Montant]];Tableau1[#Données])");
    // A column named with the separator round-trips.
    for src in ["SUM(Tableau1[Montant;net])", "SUM(Tableau1[@Montant;net])"] {
        let shown = print_input(&parse(src).unwrap(), FormulaLocale::Fr, |_| false).unwrap();
        assert_eq!(input(&shown), src, "{shown}");
    }
}

#[test]
fn french_bindings_match_non_ascii_case() {
    // `DÉJÀ` refers to the LET name `déjà`, not to a function.
    assert_eq!(input("LET(déjà;7;DÉJÀ+1)"), "LET(déjà,7,DÉJÀ+1)");
    let expr = parse("LET(déjà,7,DÉJÀ+1)").unwrap();
    assert_eq!(print_input(&expr, FormulaLocale::Fr, |_| false).unwrap(), "LET(déjà;7;DÉJÀ+1)");
}
