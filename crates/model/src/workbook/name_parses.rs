//! The parsed trees `DefinedNames` keeps beside its definitions' text.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gridcraft_formula::Expr;

use super::{DefinedName, Workbook};

fn defined(name: String, formula: String) -> DefinedName {
    DefinedName { name, scope: None, formula, comment: String::new(), hidden: false }
}

/// A definition of one of several shapes, so no two neighbours look alike.
fn definition(index: usize) -> String {
    match index % 5 {
        0 => format!("Sheet1!$A${}", index + 1),
        1 => format!("SUM(Sheet1!$B$1:$B${})*{index}", index + 2),
        2 => format!("LAMBDA(amount,amount+{index})"),
        3 => format!("{index}/7"),
        _ => format!("IF(Sheet1!$C${index}>0,\"yes {index}\",\"no\")"),
    }
}

/// The addresses of the trees stored for each definition text.
fn trees_by_text(wb: &Workbook) -> HashMap<String, HashSet<*const Expr>> {
    let mut out: HashMap<String, HashSet<*const Expr>> = HashMap::new();
    for (i, n) in wb.names.iter().enumerate() {
        if let Some(tree) = wb.names.parsed(i) {
            out.entry(n.formula.clone()).or_default().insert(Arc::as_ptr(tree));
        }
    }
    out
}

#[test]
fn a_swap_that_keeps_the_length_keeps_the_later_names_trees() {
    let mut wb = Workbook::new();
    {
        let mut names = wb.names_mut();
        for i in 0..230 {
            names.push(defined(format!("Item{i}"), definition(i)));
        }
        // Irregular entries: a text that doesn't parse, and a repeat of an earlier text after a gap.
        names[57].formula = "SUM(".into();
        names[171].formula = definition(140);
    }
    let before = trees_by_text(&wb);
    // Keep the trees alive, so an address seen again can only be the same tree.
    let held: Vec<_> = (0..wb.names.len()).filter_map(|i| wb.names.parsed(i).cloned()).collect();
    {
        let mut names = wb.names_mut();
        names.remove(93);
        names.push(defined("Fresh".into(), "LET(base,Sheet1!$D$4,base*3)".into()));
    }
    assert_eq!(wb.names.len(), 230, "one removed and one pushed keeps the length");
    for (i, n) in wb.names.iter().enumerate() {
        let fresh = gridcraft_formula::parse_name(&n.formula).ok();
        assert_eq!(wb.names.parsed(i).map(|t| &**t), fresh.as_ref(), "the tree of '{}' is the parse of its text", n.name);
        // A name that didn't change keeps a tree parsed before (one of a repeated text's trees),
        // not a new parse.
        if let Some(tree) = wb.names.parsed(i).filter(|_| n.name != "Fresh") {
            assert!(before[&n.formula].contains(&Arc::as_ptr(tree)), "'{}' keeps its tree", n.name);
        }
    }
    assert!(wb.names.parses_follow_texts());
    drop(held);
}

#[test]
fn a_name_pushed_without_a_guard_is_parsed_and_moves_the_revision() {
    let mut wb = Workbook::new();
    for formula in ["Sheet1!$A$1", "SUM(", "0"] {
        let revision = wb.names_revision();
        wb.names.push(defined(format!("Pushed{}", wb.names.len()), formula.into()));
        assert_ne!(wb.names_revision(), revision);
        assert!(wb.names.parses_follow_texts());
        let fresh = gridcraft_formula::parse_name(formula).ok();
        assert_eq!(wb.names.parsed(wb.names.len() - 1).map(|t| &**t), fresh.as_ref());
    }
}

// End of File //
