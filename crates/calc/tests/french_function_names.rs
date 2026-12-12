use gridcraft_calc::is_known_function;
use gridcraft_formula::FormulaLocale;
use std::collections::HashSet;

#[test]
fn every_french_name_belongs_to_a_known_function() {
    let names = FormulaLocale::Fr.aliases();
    assert_eq!(names.len(), 383, "{}", names.len());
    let mut seen = HashSet::new();
    for (en, fr) in names {
        assert!(is_known_function(en), "{en} is not a GridCraft function");
        assert_ne!(en, fr, "{en} needs no alias");
        // A French name that is another function's English name would call the wrong function.
        assert!(!is_known_function(fr), "{fr} ({en}) shadows an English function");
        assert!(seen.insert(fr.to_uppercase()), "{fr} is listed twice");
    }
}
