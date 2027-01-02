//! Saved results on worker threads: a formula whose saved scalar stands in while its function
//! or workbook is unavailable gives the same value, and is reported with the same reason, when
//! its level is wide enough to be calculated on worker threads as on one thread.

use super::*;
use crate::SavedFormulaReason::{self, ExternalWorkbook, UnknownFunction};

/// Rows of the workbook: two levels of this many formulas, each wide enough for the default
/// `PARALLEL_MIN` with the saved formulas left out.
const ROWS: u32 = 1_200;

/// The row whose formula catches the unavailable function itself, so its saved result is not
/// used: the one formula shaped differently from the rest.
const CAUGHT: u32 = 11;

/// What column B of row `r` holds: its formula and, for a formula with a saved result, that
/// result and the reason it is kept for, if it is.
fn row(r: u32) -> (String, Option<(f64, Option<SavedFormulaReason>)>) {
    match r % 7 {
        _ if r == CAUGHT => (format!("=IFERROR(AddInFunction(),A{r})"), Some((4.0, None))),
        0 => (format!("=AddInFunction(A{r})"), Some((f64::from(r) * 10.0, Some(UnknownFunction)))),
        3 => (format!("='[2]Output'!A1+A{r}"), Some((f64::from(r) + 0.5, Some(ExternalWorkbook)))),
        // Reaches the unavailable function only in the rows past the middle.
        5 => (format!("=IF(A{r}>{},AddInFunction(),A{r})", ROWS / 2), Some((-1.0, (r > ROWS / 2).then_some(UnknownFunction)))),
        _ => (format!("=A{r}*2"), None),
    }
}

/// The workbook on `threads` threads, opened keeping saved results, and what was kept.
fn book(threads: u32) -> (T, Vec<(Key, SavedFormulaReason)>) {
    let mut t = T::new().threads(threads);
    // `PARALLEL_MIN`'s default, whatever `GRIDCRAFT_PARALLEL_MIN` says.
    t.calc.parallel_min = 512;
    let sh = t.wb.sheet_mut(0).unwrap();
    for r in 1..=ROWS {
        sh.set_value(c(&format!("A{r}")), Value::Number(f64::from(r)));
        let (formula, saved) = row(r);
        let cell = Cell::formula(Formula::new(&formula));
        let cell = match saved {
            Some((value, _)) => Cell { value: Value::Number(value), ..cell },
            None => cell,
        };
        sh.cells.set(c(&format!("B{r}")), cell);
        sh.cells.set(c(&format!("C{r}")), Cell::formula(Formula::new(&format!("=B{r}+1"))));
    }
    let kept = t.calc.recalc_all_with_saved_unavailable(&mut t.wb);
    (t, kept)
}

#[test]
fn saved_results_are_kept_on_worker_threads_as_on_one_thread() {
    let (one, kept_on_one) = book(1);
    let (four, kept_on_four) = book(4);
    four.assert_workers_ran("saved results");
    same_values(&one, &four, "saved results on four threads");
    assert_eq!(kept_on_four, kept_on_one);
    // What the rows say is kept, whatever either run gave.
    let expected: Vec<(Key, SavedFormulaReason)> =
        (1..=ROWS).filter_map(|r| row(r).1.and_then(|(_, reason)| reason).map(|reason| ((0, c(&format!("B{r}"))), reason))).collect();
    assert!(expected.len() > 300, "{} rows keep a saved result", expected.len());
    assert_eq!(kept_on_four, expected);
    for r in 1..=ROWS {
        let value = match row(r).1 {
            Some((saved, Some(_))) => saved,
            Some((_, None)) => f64::from(r),
            None => f64::from(r) * 2.0,
        };
        assert_eq!(four.num(&format!("B{r}")), value, "B{r}");
        // The level after reads what was kept.
        assert_eq!(four.num(&format!("C{r}")), value + 1.0, "C{r}");
    }
}
