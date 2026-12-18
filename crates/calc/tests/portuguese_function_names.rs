use gridcraft_calc::is_known_function;
use gridcraft_formula::FormulaLocale;
use std::collections::HashSet;

#[test]
fn every_portuguese_name_belongs_to_a_known_function() {
    let names = FormulaLocale::PtBr.aliases();
    assert!(names.len() > 400, "{}", names.len());
    let mut seen = HashSet::new();
    for (en, pt) in names {
        assert!(is_known_function(en), "{en} is not a GridCraft function");
        assert_ne!(en, pt, "{en} needs no alias");
        // A Portuguese name that is another function's English name would call the wrong function.
        assert!(!is_known_function(pt), "{pt} ({en}) shadows an English function");
        assert!(seen.insert(pt.to_uppercase()), "{pt} is listed twice");
    }
}
