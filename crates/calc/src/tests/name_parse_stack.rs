//! A defined name's definition parsed while a formula is being evaluated, deep in the native stack:
//! the parse counts against the evaluation's stack budget, so it stops with the evaluator's answer
//! instead of overflowing the thread.

use super::*;

/// `inner` inside `levels` nested `SUM(`.
fn summed(inner: &str, levels: usize) -> String {
    format!("{}{inner}{}", "SUM(".repeat(levels), ")".repeat(levels))
}

/// Runs `f` on a thread with 1 MiB of stack, as much as the Windows main thread and wasm32 have.
fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().stack_size(1 << 20).spawn(f).unwrap().join().unwrap();
}

/// Three names: `outer`, 250 levels of nested `SUM(` around `middle`, 120 levels around `bottom`,
/// defined as `bottom`, which gives A1's 7.
fn three_names(t: &mut T, bottom: &str) {
    t.set("A1", "7");
    t.name("outer", &summed("middle", 250));
    t.name("middle", &summed("bottom", 120));
    t.name("bottom", bottom);
}

#[test]
fn a_name_parsed_deep_in_an_evaluation_stops_with_num_on_a_small_stack() {
    on_small_stack(|| {
        let mut t = T::new();
        // `bottom`'s 230 levels are in the branch IF doesn't take: as long to parse, but evaluating
        // `outer` stays under the evaluator's own depth limit, so only the parse can stop it.
        three_names(&mut t, &format!("IF(TRUE,Sheet1!$A$1,{})", summed("1", 230)));
        // Alone in its pass, `outer` has `bottom` parsed below 370 levels of `outer` and `middle`.
        t.set("E1", "=outer");
        assert_eq!(t.get("E1"), Value::Error(CellError::Num), "the parse of `bottom` runs out of the budget");
        // Read from near the top of the stack, the same names give A1's value.
        t.set("E2", "=bottom");
        t.set("E3", "=middle");
        assert_eq!((t.num("E2"), t.num("E3")), (7.0, 7.0));
    });
}

#[test]
fn a_name_parsed_deep_in_a_chain_of_cells_stops_as_the_same_nesting_written_in_cells_does() {
    // E1 reads F1 from inside 250 nested `SUM(`, so F1 is calculated on demand, far down the stack.
    // Written in cells, F1's 120 levels around G1 and G1's 230 around A1 run past the evaluator's
    // budget, and the cell that does is calculated again from the top. Written as names, F1 reads
    // `middle`, whose definition has `bottom` parsed past the same budget: it stops alike, so F1 is
    // calculated again from the top too, and every cell gets A1's value either way.
    on_small_stack(|| {
        let mut inline = T::new();
        inline.set("A1", "7");
        inline.set("G1", &format!("={}", summed("A1", 230)));
        inline.set("F1", &format!("={}", summed("G1", 120)));
        inline.set("E1", &format!("={}", summed("F1", 250)));
        let mut named = T::new();
        three_names(&mut named, &summed("Sheet1!$A$1", 230));
        named.set("F1", "=middle");
        named.set("E1", &format!("={}", summed("F1", 250)));
        for t in [&mut inline, &mut named] {
            t.calc.recalc_all(&mut t.wb);
        }
        assert_eq!((inline.num("E1"), inline.num("F1")), (7.0, 7.0), "written in cells");
        assert_eq!((named.num("E1"), named.num("F1")), (7.0, 7.0), "written as names");
    });
}
