//! Formulas holding names under iterative calculation: while it is on, a formula holding a defined
//! name, a LET variable, a LAMBDA parameter or a call to a function not built in is dynamic, as
//! every such formula was before names were resolved, so loops through such a formula or fed by
//! one move at every calculation; while it is off, such formulas are static precedents.

use super::names::define;
use super::*;

/// The loops of [`loop_sheet`] that move at every calculation (the plain loop Q1 is checked on its own).
const MOVING: [&str; 6] = ["B1", "E1", "E2", "K1", "P1", "P2"];

/// Unrelated edits: other cells, other values, a text, and a cell edited again after a gap.
const UNRELATED: [(&str, &str); 5] = [("H7", "5"), ("J3", "11"), ("A20", "word"), ("H7", "2"), ("C30", "-4")];

/// A sheet under iterative calculation at `max_iterations`, with a self-loop through a name (B1),
/// a two-cell loop through a name (E1, E2), a self-loop and a two-cell loop fed by a name reader
/// (N1 reads Z40 through `plain_far`; K1, and P1 with P2), and a plain self-loop Q1.
fn loop_sheet(max_iterations: u32) -> T {
    let mut t = T::iterative(max_iterations, 0.001);
    define(&mut t, "self_cell", None, "Sheet1!$B$1");
    define(&mut t, "pair_back", None, "Sheet1!$E$2");
    define(&mut t, "plain_far", None, "Sheet1!$Z$40");
    t.set("Z40", "3");
    for (at, formula) in [
        ("B1", "=self_cell+1"),
        ("E1", "=pair_back+2"),
        ("E2", "=E1*1"),
        ("N1", "=plain_far*2"),
        ("K1", "=K1+N1"),
        ("P1", "=P2+N1"),
        ("P2", "=P1*1"),
        ("Q1", "=Q1+1"),
    ] {
        t.set(at, formula);
    }
    t
}

/// The values of `cells` in `t`.
fn values(t: &T, cells: &[&str]) -> Vec<f64> {
    cells.iter().map(|at| t.num(at)).collect()
}

/// Makes the unrelated edits one by one and asserts that each moves every loop of [`MOVING`] by one
/// batch: B1 by the count, K1 by six times it (N1 is 6), the two-cell loops by what their first
/// edit moved them, and Q1 not at all.
fn assert_each_edit_moves_one_batch(t: &mut T, max_iterations: u32, what: &str) {
    let count = f64::from(max_iterations);
    let mut first: Option<Vec<f64>> = None;
    for (at, input) in UNRELATED {
        let before = values(t, &MOVING);
        let plain = t.num("Q1");
        t.set(at, input);
        let after = values(t, &MOVING);
        let moved: Vec<f64> = after.iter().zip(&before).map(|(a, b)| a - b).collect();
        assert_eq!(moved[0], count, "{what}, {at} = {input}: B1 moves by the count");
        assert_eq!(moved[3], 6.0 * count, "{what}, {at} = {input}: K1 moves by the count times N1");
        assert!(moved.iter().all(|m| *m > 0.0), "{what}, {at} = {input}: every loop moves: {moved:?}");
        match &first {
            None => first = Some(moved),
            Some(f) => assert_eq!(&moved, f, "{what}, {at} = {input}: each edit moves the loops alike"),
        }
        assert_eq!(t.num("Q1"), plain, "{what}, {at} = {input}: the plain loop stands still");
    }
}

#[test]
fn loops_through_or_fed_by_names_move_one_batch_per_unrelated_edit() {
    for max_iterations in [100, 37, 1] {
        let mut t = loop_sheet(max_iterations);
        assert_eq!(t.num("Q1"), f64::from(max_iterations), "Q1 iterates on entry");
        assert_each_edit_moves_one_batch(&mut t, max_iterations, &format!("{max_iterations} iterations"));
    }
}

/// Undo, redo and a rollback put the workbook back and build the graph again without calculating:
/// the loops then move at the next edits as before.
#[test]
fn loops_through_names_move_after_a_rebuild() {
    for max_iterations in [100, 37, 1] {
        let mut t = loop_sheet(max_iterations);
        t.set("H7", "9");
        let before = values(&t, &MOVING);
        t.calc.rebuild(&t.wb);
        assert_eq!(values(&t, &MOVING), before, "{max_iterations} iterations: a rebuild calculates nothing");
        assert_each_edit_moves_one_batch(&mut t, max_iterations, &format!("{max_iterations} iterations, after a rebuild"));
    }
}

/// In manual mode a change of the setting calculates nothing; the next edit builds the graph for
/// the new setting before it calculates its own cells, and F9 then moves every loop once.
#[test]
fn the_setting_switched_in_manual_mode_takes_effect_at_the_next_edit_and_f9() {
    for max_iterations in [100, 37, 1] {
        let count = f64::from(max_iterations);
        let mut t = loop_sheet(max_iterations);
        t.wb.calc.mode = gridcraft_model::CalcMode::Manual;
        let readers = ["B1", "E1", "N1"];
        let dynamic = |t: &T| readers.iter().map(|at| t.calc.graph.is_dynamic((0, c(at)))).collect::<Vec<_>>();
        assert_eq!(dynamic(&t), [true; 3], "{max_iterations} iterations: name readers are dynamic under iteration");
        let held = values(&t, &MOVING);
        // Off, on, on again (no change), off, on: each edit in between finds the graph built for
        // the setting it calculates with.
        for (step, (iterative, (at, input))) in [false, true, true, false, true].into_iter().zip(UNRELATED).enumerate() {
            t.wb.calc.iterative = iterative;
            t.set(at, input);
            assert_eq!(dynamic(&t), [iterative; 3], "{max_iterations} iterations, step {step}: the graph follows the setting");
            assert_eq!(values(&t, &MOVING), held, "{max_iterations} iterations, step {step}: manual mode calculates only the edit");
        }
        let plain = t.num("Q1");
        t.calc.recalc_all(&mut t.wb);
        let moved: Vec<f64> = values(&t, &MOVING).iter().zip(&held).map(|(a, b)| a - b).collect();
        assert_eq!((moved[0], moved[3]), (count, 6.0 * count), "{max_iterations} iterations: F9 moves the loops by one batch");
        assert_eq!(t.num("Q1") - plain, count, "{max_iterations} iterations: F9 moves the plain loop too");
        t.wb.calc.mode = gridcraft_model::CalcMode::Automatic;
        assert_each_edit_moves_one_batch(&mut t, max_iterations, &format!("{max_iterations} iterations, after manual mode"));
    }
}

/// With iteration off, a formula reading a name, a LET variable or a LAMBDA is recalculated no more
/// often than the same formula written with plain references; with it on, more often.
#[test]
fn with_iteration_off_name_readers_stay_static() {
    let named = [("D1", "=plain_far*2"), ("D2", "=LET(width,Z41,width+1)"), ("D3", "=twice(Z42)"), ("D5", "=plain_far+D1")];
    let plain = [("D1", "=Z40*2"), ("D2", "=Z41+1"), ("D3", "=Z42*2"), ("D5", "=Z40+D1")];
    let sheet = |formulas: &[(&str, &str)], iterative: bool| {
        let mut t = T::new();
        t.wb.calc.iterative = iterative;
        define(&mut t, "plain_far", None, "Sheet1!$Z$40");
        define(&mut t, "twice", None, "LAMBDA(amount,amount*2)");
        for (at, value) in [("Z40", "3"), ("Z41", "8"), ("Z42", "-1")] {
            t.set(at, value);
        }
        for (at, formula) in formulas {
            t.set(at, formula);
        }
        t
    };
    for iterative in [false, true] {
        let (mut with_names, mut without) = (sheet(&named, iterative), sheet(&plain, iterative));
        for (at, input) in [("H7", "5"), ("Z41", "2"), ("J3", "11"), ("Z40", "7"), ("H7", "1")] {
            with_names.set(at, input);
            without.set(at, input);
            let (counted, baseline) = (with_names.calc.last_recalc_cells, without.calc.last_recalc_cells);
            if iterative {
                assert!(counted > baseline, "iteration on, {at} = {input}: name readers recalculate, {counted} against {baseline}");
            } else {
                assert_eq!(counted, baseline, "iteration off, {at} = {input}: as many cells as without names");
            }
            assert!(value_differences(&with_names.wb, &without.wb, "plain references").is_empty(), "iterative {iterative}, {at} = {input}");
        }
    }
}
