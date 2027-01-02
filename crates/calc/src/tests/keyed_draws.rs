//! Keyed random draws (`PassHost::random` in `recalc/pass_host.rs`): a draw is a hash of the
//! calculation's seed, the drawing formula's cell, the iteration and the number of the draw within
//! the formula's evaluation, so a formula evaluated again in the same calculation draws the same
//! numbers, and what it draws depends on no other formula's draws.

use super::*;

const READERS: [(&str, &str); 2] = [("INDIRECT", "=INDIRECT(\"B\"&$J$1)+0"), ("OFFSET", "=OFFSET(B1,2,0)+0")];

/// A sheet where `reader` in A1 reads B3, which A3 covers when it gives an array
/// (`array_formula`): D4 reads F6, which E6 covers once H1 is 1, so A3's array is laid out a round
/// after the retry. G9 draws (RAND), and so do the `cells` given.
/// `names` are defined first. Returns the workbook calculated after H1 is set.
fn drawing_sheet(names: &[(&str, &str)], reader: &str, array_formula: &str, cells: &[(&str, &str)]) -> T {
    let mut t = T::new();
    for (name, body) in names {
        t.name(name, body);
    }
    t.set("J1", "3");
    t.set("A1", reader);
    t.set("E6", "=IF($H$1,SEQUENCE(1,2),0)");
    t.set("D4", "=F6+0");
    t.set("A3", array_formula);
    t.set("G9", "=RAND()");
    for (at, formula) in cells {
        t.set(at, formula);
    }
    t.set("H1", "1");
    t
}

/// A3 laying out its array a round after the retry, once D4 reads a true value.
const LATE_A3: &str = "=IF(D4,SEQUENCE(1,2),0)";

/// Keyed draws: a formula run again in a later round of the same calculation draws the same
/// numbers. A1 reads through INDIRECT a cell of A3's drawn array, laid out after A1 in row order;
/// A3 reads H5 through INDIRECT as well, so it is dynamic and runs again with A1 in every round
/// that runs the dynamic formulas. Were A3 to draw other numbers in a later round, A1, evaluated
/// before it, would hold the round before's B3. Arrays: RANDARRAY, SEQUENCE sized and started by
/// RANDBETWEEN, and a named LAMBDA drawing three numbers. H1 takes values out of order, a repeat
/// after a gap and a clear.
#[test]
fn a_formula_draws_the_same_numbers_in_every_round_of_a_calculation() {
    let arrays = [
        "=RANDARRAY(1,2+$H$1)+N(INDIRECT(\"H5\"))",
        "=SEQUENCE(1,RANDBETWEEN(2,6),RANDBETWEEN(1,1000000))+$H$1+N(INDIRECT(\"H5\"))",
        "=Triple($H$1)+N(INDIRECT(\"H5\"))",
    ];
    for array in arrays {
        let mut t = T::new();
        t.name("Triple", "=LAMBDA(shift,HSTACK(RAND(),RAND()+shift,RANDBETWEEN(1,9)))");
        t.set("A1", "=INDIRECT(\"B3\")+0");
        t.set("A3", array);
        for input in [Some("3"), Some("0"), Some("5"), None, Some("3")] {
            match input {
                Some(text) => t.set("H1", text),
                None => {
                    t.wb.sheet_mut(0).unwrap().remove_cell(c("H1"));
                    t.calc.cells_changed(&mut t.wb, &[(0, c("H1"))]);
                }
            }
            let label = format!("{array}, H1 {input:?}");
            assert!(matches!(t.get("B3"), Value::Number(_)), "{label}: B3 holds a drawn number");
            assert_eq!(t.get("A1"), t.get("B3"), "{label}: A1 reads B3");
        }
    }
}

/// Keyed draws: what a formula draws doesn't depend on how many rounds the calculation runs. G9
/// (RAND) and G10 (a name that draws) draw the same where A3's late array makes the calculation
/// run more rounds as where A3 holds no array, in that calculation and in the next.
#[test]
fn a_draw_does_not_depend_on_the_rounds() {
    let names = [("Noise", "=RAND()")];
    let cells = [("G10", "=Noise*1")];
    for (kind, reader) in READERS {
        let [mut settles, mut still] = [LATE_A3, "=IF(D4,7,0)"].map(|array_formula| drawing_sheet(&names, reader, array_formula, &cells));
        let draws = |t: &T| (t.get("G9"), t.get("G10"));
        assert_eq!(draws(&settles), draws(&still), "{kind} reader: the same draws");
        settles.set("J9", "1");
        still.set("J9", "1");
        assert_eq!(draws(&settles), draws(&still), "{kind} reader: the same draws after");
    }
}

/// Keyed draws still differ where they should: each draw within one evaluation (RAND twice in a
/// formula, the cells of a RANDARRAY, RANDBETWEEN beside RAND), and each calculation from the one
/// before, so an edit that recalculates a drawing formula gives it new numbers.
#[test]
fn draws_differ_within_a_formula_and_between_calculations() {
    let mut t = T::new();
    t.set("A1", "=RAND()-RAND()");
    t.set("B1", "=RANDARRAY(1,5)");
    t.set("C3", "=RANDBETWEEN(1,1000000)+RAND()");
    t.set("D5", "=RAND()+$H$1*0");
    assert_ne!(t.num("A1"), 0.0, "two draws in one formula");
    let row: Vec<f64> = ["B1", "C1", "D1", "E1", "F1"].iter().map(|at| t.num(at)).collect();
    for (i, x) in row.iter().enumerate() {
        assert!(row[i + 1..].iter().all(|y| y != x), "RANDARRAY's cells repeat: {row:?}");
    }
    assert_ne!(t.num("C3").fract(), 0.0, "RAND beside RANDBETWEEN");
    let before = [t.num("D5"), t.num("B1"), t.num("C3")];
    t.set("H1", "4");
    t.set("H1", "9");
    let after = [t.num("D5"), t.num("B1"), t.num("C3")];
    assert!(before.iter().zip(&after).all(|(x, y)| x != y), "an edit draws again: {before:?} then {after:?}");
}

/// A draw is keyed to its formula's cell and sheet, so formulas draw apart in one calculation:
/// RAND in three cells (one far off), RANDARRAY as a row and a column, two RANDBETWEENs with the
/// same bounds, and RAND at A1 of a second sheet, the address of a RAND on the first. Every plain
/// draw differs from every other, and the two RANDBETWEENs differ.
#[test]
fn draws_differ_between_formulas_in_one_calculation() {
    let mut t = T::new();
    t.wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Other")));
    let first = [("A1", "=RAND()"), ("B4", "=RAND()"), ("Z40", "=RAND()"), ("E7", "=RANDARRAY(1,3)"), ("H2", "=RANDARRAY(2,1)")];
    let between = [("C2", "=RANDBETWEEN(1,1000000000)"), ("F3", "=RANDBETWEEN(1,1000000000)")];
    for (at, formula) in first.iter().chain(&between) {
        t.wb.sheet_mut(0).unwrap().cells.set(c(at), Cell::formula(Formula::new(formula)));
    }
    t.wb.sheet_mut(1).unwrap().cells.set(c("A1"), Cell::formula(Formula::new("=RAND()")));
    t.calc.recalc_all(&mut t.wb);
    let mut draws: Vec<(String, f64)> = ["A1", "B4", "Z40", "E7", "F7", "G7", "H2", "H3"].iter().map(|at| (at.to_string(), t.num(at))).collect();
    draws.push(("Other!A1".to_string(), t.wb.sheet(1).unwrap().value(c("A1")).as_f64().unwrap_or(f64::NAN)));
    for (i, (at, x)) in draws.iter().enumerate() {
        assert!(x.is_finite(), "{at}: {x}");
        for (other, y) in &draws[i + 1..] {
            assert_ne!(x, y, "{at} and {other} drew the same number");
        }
    }
    assert_ne!(t.num("C2"), t.num("F3"), "the two RANDBETWEENs");
}

/// Under iterative calculation the iteration is part of a draw's key, so a formula draws other
/// numbers in each iteration. A1 keeps its first draw, draws again in the next iteration and
/// compares: -1 when it drew the same number, -2 when not. Varied: RAND, RANDBETWEEN, and a cell
/// of RANDARRAY.
#[test]
fn under_iterative_calculation_a_formula_draws_anew_in_each_iteration() {
    for draw in ["RAND()", "RANDBETWEEN(1,1000000)", "INDEX(RANDARRAY(1,3),2)"] {
        let mut t = T::iterative(10, 0.001);
        t.set("A1", &format!("=IF(A1=0,{draw},IF(A1<0,A1,IF(A1={draw},-1,-2)))"));
        assert_eq!(t.num("A1"), -2.0, "{draw}: the second iteration drew another number");
    }
}

/// Keyed draws across a suspension: E1 draws, then reads through INDIRECT the end of a chain of
/// 100 formulas, deeper than the evaluator nests (`MAX_NESTED` in `pass_host.rs`). An edit at the
/// chain's head recalculates the chain, so E1's evaluation is suspended after it drew, the chain
/// is calculated, and E1 starts again: it draws what it drew before the suspension. A twin edited
/// at a cell nothing reads (no suspension, the same seeds) draws the same numbers. Varied:
/// RANDARRAY, RANDBETWEEN beside RAND, and a named LAMBDA that draws; the chain steps by 1, 2 or
/// 3, with one step through MAX; the edits take values out of order.
#[test]
fn a_formula_suspended_and_restarted_draws_as_one_that_is_not() {
    let drawers = [
        "=RANDARRAY(1,3)+INDIRECT(\"A\"&$J$1)*0",
        "=HSTACK(RANDBETWEEN(1,1000000),RAND(),RAND()*7)+INDIRECT(\"A\"&$J$1)*0",
        "=Spread(3)+INDIRECT(\"A\"&$J$1)*0",
    ];
    let twin = |drawer: &str| {
        let mut t = T::new();
        t.name("Spread", "=LAMBDA(scale,HSTACK(RAND()*scale,RAND(),RANDBETWEEN(1,9)))");
        t.set("J1", "100");
        t.set("A1", "1");
        for row in 2..=100 {
            let step = if row == 57 { format!("=MAX(A{},0)+2", row - 1) } else { format!("=A{}+{}", row - 1, row % 3 + 1) };
            t.set(&format!("A{row}"), &step);
        }
        t.set("E1", drawer);
        t
    };
    let drawn = |t: &T| ["E1", "F1", "G1"].map(|at| t.get(at));
    for drawer in drawers {
        let (mut suspended, mut plain) = (twin(drawer), twin(drawer));
        for input in ["5", "2", "9"] {
            suspended.set("A1", input);
            plain.set("Y9", input);
            let label = format!("{drawer}, edit {input}");
            assert_eq!(drawn(&suspended), drawn(&plain), "{label}: the same draws");
            assert!(drawn(&suspended).iter().all(|value| matches!(value, Value::Number(_))), "{label}: {:?}", drawn(&suspended));
        }
    }
}
